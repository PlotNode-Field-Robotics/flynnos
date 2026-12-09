//! A stand-in for `ssh arcade` (forced command `flynnos-mcp`) for tests and
//! for trying PORTAL without ARCADE: speaks MCP on stdio and answers the
//! reads PORTAL makes with fixed sample data.
//!
//! ```text
//! fake-arcade [--exit-after N]     exit after N tool calls (link-loss tests)
//!             [--fail-system]      answer @system with a tool error
//!             [--read-only]        refuse every write as `read_only`
//!             [--drop-on-apply]    close the link instead of answering a write
//!             [--unknown-outcome]  answer a write with `mws.outcome: unknown`
//!             [--huge-reply]       answer the first tool call with one 9 MiB line
//! ```

use portal_live::fake_tickets::Fake;
use portal_live::fixtures;
use serde_json::{Value, json};
use std::io::{BufRead, Write};

fn tool_ok(body: Value) -> Value {
    json!({"content": [{"type": "text", "text": body.to_string()}], "structuredContent": body, "isError": false})
}

fn tool_err(code: &str, message: &str) -> Value {
    let body = json!({"error": {"code": code, "message": message}});
    json!({"content": [{"type": "text", "text": body.to_string()}], "structuredContent": body, "isError": true})
}

fn wrap((is_err, body): (bool, Value)) -> Value {
    json!({"content": [{"type": "text", "text": body.to_string()}], "structuredContent": body, "isError": is_err})
}

fn call(name: &str, args: &Value, fail_system: bool, t: &mut Fake) -> Value {
    let ids: Vec<&str> = args["ids"]
        .as_array()
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    match (name, ids.as_slice()) {
        ("get", ["@system"]) if fail_system => tool_err("unavailable", "system status is off"),
        ("get", ["@system"]) => tool_ok(fixtures::registry_reply(
            "@system",
            fixtures::system_fields(),
        )),
        ("get", ["@logs"]) => tool_ok(fixtures::registry_reply(
            "@logs",
            fixtures::logs_registry_fields(),
        )),
        ("get", ["@activity"]) => tool_ok(fixtures::registry_reply(
            "@activity",
            fixtures::activity_fields(),
        )),
        ("get", [first, ..]) if first.starts_with("FT-") => tool_ok(t.get(args)),
        ("get", ["@categories"]) => tool_ok(
            json!({"items": [{"id": "@categories", "kind": "registry", "fields": {"categories": [{"code": "home"}, {"code": "home.shed"}], "default": "unsorted"}}]}),
        ),
        ("history", _) => {
            tool_ok(json!({"items": [{"id": args["ids"][0], "entries": [], "total": 0}]}))
        }
        ("plan", _) => wrap(t.plan(args)),
        ("apply", _) => wrap(t.apply(args)),
        ("comment", _) => wrap(t.comment(args)),
        ("release", _) => wrap(t.release(args)),
        ("find", _)
            if args["queries"][0]["fields"].is_array()
                && args["queries"][0]["count_only"] != true =>
        {
            tool_ok(t.find(&args["queries"][0]))
        }
        ("brief", _) => tool_ok(fixtures::brief_reply()),
        ("find", _) if args["queries"][0]["view"] == "logs" => tool_ok(fixtures::logs_find_reply()),
        ("find", _) => tool_ok(fixtures::find_reply()),
        _ => tool_err("not_found", "the fake ARCADE does not serve that"),
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let exit_after: Option<u64> = args
        .iter()
        .position(|a| a == "--exit-after")
        .and_then(|i| args.get(i + 1)?.parse().ok());
    let fail_system = args.iter().any(|a| a == "--fail-system");
    let mut tickets = Fake::new(args.iter().any(|a| a == "--read-only"));
    let drop_on_apply = args.iter().any(|a| a == "--drop-on-apply");
    let unknown = args.iter().any(|a| a == "--unknown-outcome");
    let huge = args.iter().any(|a| a == "--huge-reply");
    let mut calls = 0u64;
    let stdin = std::io::stdin();
    let mut out = std::io::stdout().lock();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        let Ok(msg) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let Some(id) = msg.get("id").cloned() else {
            continue; // a notification
        };
        let result = match msg["method"].as_str() {
            Some("initialize") => json!({
                "protocolVersion": "2025-06-18", "capabilities": {"tools": {}},
                "serverInfo": {"name": "flynnos-mcp", "version": "0.0.0-fake"}
            }),
            Some("tools/call") => {
                if exit_after.is_some_and(|n| calls >= n) {
                    eprintln!("fake-arcade: closing as asked");
                    std::process::exit(0);
                }
                calls += 1;
                if huge {
                    let pad = "x".repeat(9 << 20);
                    let _ = writeln!(
                        out,
                        "{{\"jsonrpc\":\"2.0\",\"id\":{id},\"result\":\"{pad}\"}}"
                    );
                    let _ = out.flush();
                    continue;
                }
                let tool = msg["params"]["name"].as_str().unwrap_or("");
                let is_write = matches!(tool, "apply" | "comment" | "release");
                if drop_on_apply && is_write {
                    std::process::exit(0);
                }
                if unknown && is_write {
                    let body = json!({"error": {"code": "unavailable", "message": "the store did not answer"},
                        "mws": {"shape": "write-result/0.2", "outcome": "unknown", "repeat": "same_key", "message": "the store did not answer"}});
                    let r = wrap((true, body));
                    let _ = writeln!(out, "{}", json!({"jsonrpc": "2.0", "id": id, "result": r}));
                    let _ = out.flush();
                    continue;
                }
                call(
                    msg["params"]["name"].as_str().unwrap_or(""),
                    &msg["params"]["arguments"],
                    fail_system,
                    &mut tickets,
                )
            }
            _ => {
                let e = json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": "no such method"}});
                let _ = writeln!(out, "{e}");
                continue;
            }
        };
        let _ = writeln!(
            out,
            "{}",
            json!({"jsonrpc": "2.0", "id": id, "result": result})
        );
        let _ = out.flush();
    }
}

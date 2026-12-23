//! FT-170: the real binary over stdio speaks MCP 2026-07-28 (no handshake:
//! `server/discover`, then every request carries its own `_meta`) and the
//! older `initialize` handshake, and both declare the skills extension.
//! The server asks a client for elicitation only for a form (tests/it/forms.rs);
//! none of these calls is one. Synthetic data only.

use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

const NEW: &str = "2026-07-28";
const OLD: &str = "2025-11-25";
const SKILLS: &str = "io.modelcontextprotocol/skills";

struct Srv {
    child: Child,
    stdin: ChildStdin,
    out: BufReader<ChildStdout>,
    next: u64,
    dir: std::path::PathBuf,
}

impl Drop for Srv {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn start(tag: &str) -> Srv {
    let dir = std::env::temp_dir().join(format!("fmproto-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let ledger = dir.join("disc.seg");
    let mut child = Command::new(env!("CARGO_BIN_EXE_flynnos-mcp"))
        .args([
            "--data",
            ledger.to_str().unwrap(),
            "--agent",
            "code",
            "--session",
            "s-proto",
            "--hub-idle",
            "1",
        ])
        .env_remove("FLYNNOS_AGENT")
        .env_remove("FLYNNOS_SESSION")
        .env_remove("FLYNNOS_READ_ONLY")
        .env_remove("FLYNNOS_TIME_ZONE")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let stdin = child.stdin.take().unwrap();
    let out = BufReader::new(child.stdout.take().unwrap());
    Srv {
        child,
        stdin,
        out,
        next: 0,
        dir,
    }
}

impl Srv {
    fn send(&mut self, v: &Value) {
        writeln!(self.stdin, "{v}").unwrap();
        self.stdin.flush().unwrap();
    }

    /// One request and its response (any server-to-client request on the
    /// way fails the test: the server must never ask for anything).
    fn req(&mut self, method: &str, params: Value) -> Value {
        self.next += 1;
        let id = self.next;
        self.send(&json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}));
        loop {
            let mut line = String::new();
            assert!(
                self.out.read_line(&mut line).unwrap() > 0,
                "closed on {method}"
            );
            let v: Value = serde_json::from_str(&line).unwrap();
            if let Some(m) = v.get("method").and_then(Value::as_str) {
                assert!(
                    v.get("id").is_none(),
                    "the server sent a request ({m}): {v}"
                );
                continue;
            }
            if v["id"] == json!(id) {
                return v;
            }
        }
    }
}

/// The request `_meta` of the 2026-07-28 revision.
fn meta(caps: Value) -> Value {
    json!({
        "io.modelcontextprotocol/protocolVersion": NEW,
        "io.modelcontextprotocol/clientInfo": {"name": "t", "version": "1"},
        "io.modelcontextprotocol/clientCapabilities": caps,
    })
}

#[test]
fn the_new_revision_needs_no_handshake() {
    let mut s = start("new");
    let d = s.req("server/discover", json!({"_meta": meta(json!({}))}));
    let r = &d["result"];
    assert!(d.get("error").is_none(), "{d}");
    let versions: Vec<&str> = r["supportedVersions"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert!(versions.contains(&NEW), "{d}");
    assert!(versions.contains(&OLD), "{d}");
    assert!(r["capabilities"]["tools"].is_object(), "{d}");
    assert!(r["capabilities"]["extensions"][SKILLS].is_object(), "{d}");
    // a call carries its own _meta, with no initialize before it
    let b = s.req(
        "tools/call",
        json!({"name": "brief", "arguments": {}, "_meta": meta(json!({}))}),
    );
    assert!(b.get("error").is_none(), "{b}");
    assert_ne!(b["result"]["isError"], json!(true), "{b}");
    assert!(
        b["result"]["structuredContent"]["session"].is_string(),
        "{b}"
    );
    // and a client that says it can elicit is still never asked
    let g = s.req(
        "tools/call",
        json!({"name": "get", "arguments": {"ids": ["@skill"]},
            "_meta": meta(json!({"elicitation": {}}))}),
    );
    assert!(g.get("error").is_none(), "{g}");
    let l = s.req("skills/list", json!({"_meta": meta(json!({}))}));
    assert!(l.get("error").is_none(), "{l}");
    assert_eq!(l["result"]["skills"], json!([]), "{l}");
    // a request without its _meta is refused, not guessed
    let bad = s.req("tools/list", json!({}));
    assert_eq!(bad["error"]["code"], json!(-32602), "{bad}");
}

#[test]
fn the_old_handshake_still_works() {
    let mut s = start("old");
    let i = s.req(
        "initialize",
        json!({"protocolVersion": OLD, "capabilities": {}, "clientInfo": {"name": "t", "version": "1"}}),
    );
    assert_eq!(i["result"]["protocolVersion"], OLD, "{i}");
    assert!(
        i["result"]["capabilities"]["extensions"][SKILLS].is_object(),
        "{i}"
    );
    s.send(&json!({"jsonrpc":"2.0","method":"notifications/initialized"}));
    let b = s.req("tools/call", json!({"name": "brief", "arguments": {}}));
    assert!(b.get("error").is_none(), "{b}");
    assert_ne!(b["result"]["isError"], json!(true), "{b}");
    let l = s.req("skills/list", json!({}));
    assert!(l.get("error").is_none(), "{l}");
    let g = s.req("skills/get", json!({"uri": "skill://nope/SKILL.md"}));
    assert_eq!(g["error"]["code"], json!(-32602), "{g}");
}

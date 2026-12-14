//! FT-209: the cockpit (MCP Apps). Over the real binary on stdio: the brief's
//! `_meta.ui` link and the `ui://` resource appear only for a client that
//! declares the extension, on both revisions; the resource has the app MIME
//! type and a tight CSP, and the page loads nothing from outside and never
//! uses innerHTML. Synthetic data only.

use flynnos_mcp::apps::{cockpit_uri, is_cockpit};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

const NEW: &str = "2026-07-28";
const OLD: &str = "2025-11-25";
const UI: &str = "io.modelcontextprotocol/ui";
const MIME: &str = "text/html;profile=mcp-app";
/// The plain address: it opens the view, but is not the one handed out.
const URI: &str = "ui://flynnos/cockpit";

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

fn start_cfg(tag: &str, env: &[(&str, &str)], brief_json: Option<&str>) -> Srv {
    let dir = std::env::temp_dir().join(format!("fmapps-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    if let Some(j) = brief_json {
        std::fs::create_dir_all(dir.join("sextant")).unwrap();
        std::fs::write(dir.join("sextant").join("brief.json"), j).unwrap();
    }
    let ledger = dir.join("disc.seg");
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_flynnos-mcp"));
    cmd.args([
        "--data",
        ledger.to_str().unwrap(),
        "--agent",
        "code",
        "--session",
        "s-apps",
        "--hub-idle",
        "1",
    ])
    .env_remove("FLYNNOS_AGENT")
    .env_remove("FLYNNOS_SESSION")
    .env_remove("FLYNNOS_READ_ONLY")
    .env_remove("FLYNNOS_TIME_ZONE")
    .env_remove("FLYNNOS_PORTAL_ORIGIN");
    for (k, v) in env {
        cmd.env(k, v);
    }
    let mut child = cmd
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

fn start(tag: &str) -> Srv {
    start_cfg(tag, &[], None)
}

impl Srv {
    fn send(&mut self, v: &Value) {
        writeln!(self.stdin, "{v}").unwrap();
        self.stdin.flush().unwrap();
    }

    /// One request and its response (a server-to-client request fails the test).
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

fn apps_caps() -> Value {
    json!({"extensions": {UI: {"mimeTypes": [MIME]}}})
}

fn brief_meta(list: &Value) -> Value {
    let tools = list["result"]["tools"].as_array().expect("tools");
    let b = tools.iter().find(|t| t["name"] == "brief").expect("brief");
    b["_meta"].clone()
}

#[test]
fn the_brief_links_the_cockpit_only_for_a_client_that_declares_apps() {
    let mut s = start("link");
    let with = s.req("tools/list", json!({"_meta": meta(apps_caps())}));
    let m = brief_meta(&with);
    assert_eq!(m["ui"]["resourceUri"], json!(cockpit_uri()), "{with}");
    // the view calls no tool: not even brief
    assert_eq!(m["ui"]["visibility"], json!(["model"]), "{with}");
    // the tool's other _meta is kept
    assert_eq!(m["anthropic/alwaysLoad"], json!(true), "{with}");
    // no other tool is linked
    let n = with["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|t| t["_meta"].get("ui").is_some())
        .count();
    assert_eq!(n, 1, "{with}");

    for caps in [
        json!({}),
        // the extension without the app MIME type is not support
        json!({"extensions": {UI: {}}}),
        json!({"extensions": {UI: {"mimeTypes": ["text/html"]}}}),
        json!({"extensions": {"io.modelcontextprotocol/skills": {}}}),
    ] {
        let without = s.req("tools/list", json!({"_meta": meta(caps.clone())}));
        assert!(
            brief_meta(&without).get("ui").is_none(),
            "{caps}: {without}"
        );
    }
    // a client without the extension sees the same catalog as before
    let plain = s.req("tools/list", json!({"_meta": meta(json!({}))}));
    let mut linked = with.clone();
    for t in linked["result"]["tools"].as_array_mut().unwrap() {
        if let Some(m) = t.get_mut("_meta").and_then(Value::as_object_mut) {
            m.remove("ui");
        }
    }
    assert_eq!(plain["result"], linked["result"]);
}

#[test]
fn the_old_handshake_links_it_too() {
    let mut s = start("old");
    let i = s.req(
        "initialize",
        json!({"protocolVersion": OLD, "capabilities": apps_caps(), "clientInfo": {"name": "t", "version": "1"}}),
    );
    assert!(i.get("error").is_none(), "{i}");
    s.send(&json!({"jsonrpc":"2.0","method":"notifications/initialized"}));
    let l = s.req("tools/list", json!({}));
    assert_eq!(
        brief_meta(&l)["ui"]["resourceUri"],
        json!(cockpit_uri()),
        "{l}"
    );
    let r = s.req("resources/list", json!({}));
    assert!(card(&r).is_some(), "{r}");
}

/// The cockpit row in a `resources/list` answer (the wake resources come
/// first, FT-178), if it is there.
fn card(l: &Value) -> Option<&Value> {
    l["result"]["resources"]
        .as_array()?
        .iter()
        .find(|r| r["uri"] == json!(cockpit_uri()))
}

#[test]
fn the_resource_is_listed_and_read_with_the_app_mime_and_a_tight_csp() {
    let mut s = start("res");
    let none = s.req("resources/list", json!({"_meta": meta(json!({}))}));
    assert!(card(&none).is_none(), "{none}");
    let l = s.req("resources/list", json!({"_meta": meta(apps_caps())}));
    let others = none["result"]["resources"].as_array().unwrap().len();
    assert_eq!(
        l["result"]["resources"].as_array().unwrap().len(),
        others + 1,
        "only the card is added: {l}"
    );
    let r = card(&l).expect("the card is listed");
    assert_eq!(r["mimeType"], json!(MIME));
    let csp = &r["_meta"]["ui"]["csp"];
    for k in [
        "connectDomains",
        "resourceDomains",
        "frameDomains",
        "baseUriDomains",
    ] {
        assert_eq!(csp[k], json!([]), "{k}: {l}");
    }

    let g = s.req(
        "resources/read",
        json!({"uri": URI, "_meta": meta(apps_caps())}),
    );
    assert!(g.get("error").is_none(), "{g}");
    let c = &g["result"]["contents"][0];
    assert_eq!(c["uri"], json!(URI));
    assert_eq!(c["mimeType"], json!(MIME));
    assert_eq!(c["_meta"]["ui"]["csp"], *csp, "{g}");
    let html = c["text"].as_str().expect("text");
    // the page carries its own tight CSP
    assert!(html.contains("http-equiv=\"Content-Security-Policy\""));
    for d in [
        "default-src 'none'",
        "connect-src 'none'",
        "frame-src 'none'",
        "object-src 'none'",
        "base-uri 'none'",
    ] {
        assert!(html.contains(d), "{d}");
    }
    assert!(!html.contains("unsafe-inline"));
    assert!(!html.contains("unsafe-eval"));
    // nothing loads from outside, no data goes in as markup, no tool is called
    for bad in [
        "http:",
        "https:",
        "://",
        "innerHTML",
        "outerHTML",
        "insertAdjacentHTML",
        "document.write",
        "eval(",
        "fetch(",
        "XMLHttpRequest",
        "WebSocket",
        "src=",
        "<link",
        "<iframe",
        "tools/call",
    ] {
        assert!(!html.contains(bad), "page contains {bad}");
    }
    // no Portal origin configured: none in the page, so no links
    assert!(!html.contains("portal-origin"));

    // the address handed out, and one from before the page changed, open the
    // same page under the address asked for (FT-738)
    assert!(cockpit_uri().starts_with("ui://flynnos/cockpit/"));
    for uri in [cockpit_uri(), "ui://flynnos/cockpit/00000000"] {
        let g = s.req(
            "resources/read",
            json!({"uri": uri, "_meta": meta(apps_caps())}),
        );
        let c = &g["result"]["contents"][0];
        assert_eq!(c["uri"], json!(uri), "{g}");
        assert_eq!(c["text"].as_str(), Some(html), "{uri}");
    }

    for bad in ["", "x", "/", "/zz", "/0000000g", "/000000000"] {
        let uri = format!("{URI}{bad}");
        assert_eq!(is_cockpit(&uri), bad.is_empty(), "{uri}");
    }

    // an unknown view is not found
    let nf = s.req(
        "resources/read",
        json!({"uri": "ui://flynnos/other", "_meta": meta(apps_caps())}),
    );
    // these requests carry the 2026-07-28 `_meta`, where "not found" is folded
    // into invalid params (SEP-2164); -32002 is the older handshake's code
    assert_eq!(nf["error"]["code"], json!(-32602), "{nf}");
}

#[test]
fn the_page_takes_its_portal_origin_from_owner_config_only() {
    let read = |s: &mut Srv| {
        let g = s.req(
            "resources/read",
            json!({"uri": URI, "_meta": meta(apps_caps())}),
        );
        g["result"]["contents"][0]["text"]
            .as_str()
            .unwrap_or_default()
            .to_owned()
    };
    // the owner's settings file (what the service writes from `[sextant]`)
    let mut s = start_cfg(
        "portal",
        &[],
        Some(r#"{"portal_origin":"https://portal.example"}"#),
    );
    let html = read(&mut s);
    assert!(
        html.contains("<meta name=\"portal-origin\" content=\"https://portal.example\">"),
        "{html}"
    );
    // the configured origin is the only absolute URL in the page
    assert_eq!(html.matches("https://").count(), 1);

    // a client's environment never sets it (FT-477): the shared hub would
    // show every client the first client's links
    let mut s = start_cfg(
        "portalenv",
        &[("FLYNNOS_PORTAL_ORIGIN", "https://env.example")],
        None,
    );
    assert!(!read(&mut s).contains("portal-origin"));
    let mut s = start_cfg(
        "portalboth",
        &[("FLYNNOS_PORTAL_ORIGIN", "https://env.example")],
        Some(r#"{"portal_origin":"https://portal.example"}"#),
    );
    let html = read(&mut s);
    assert!(html.contains("https://portal.example") && !html.contains("env.example"));

    // an invalid origin in the file is dropped
    for bad in [
        "https://portal.example/x\\\"><script>",
        "https://:443",
        "http://portal.example",
    ] {
        let file = format!("{{\"portal_origin\":\"{bad}\"}}");
        let mut s = start_cfg("portalbad", &[], Some(&file));
        assert!(!read(&mut s).contains("portal-origin"), "{bad}");
    }
}

#[test]
fn the_brief_result_is_unchanged_by_the_extension() {
    let mut s = start("same");
    let b = s.req(
        "tools/call",
        json!({"name": "brief", "arguments": {}, "_meta": meta(apps_caps())}),
    );
    assert!(b["result"].get("_meta").is_none(), "{b}");
    assert!(
        b["result"]["structuredContent"]["session"].is_string(),
        "{b}"
    );
}

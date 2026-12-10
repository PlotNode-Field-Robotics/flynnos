//! FT-208: the iPhone Shortcut doors, `flynnos-mcp --shortcut card|capture`.
//!
//! The real binary, over a real ledger service, with synthetic data: the card
//! door is a read (the ledger does not grow), the capture door files exactly
//! one item under its own agent name, and anything else is refused before the
//! ledger is touched. The narrow doors themselves are also checked in process.

mod common;

use common::{agent, core_of, rich_schema};
use flynnos_mcp::shortcut::Verb;
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Output, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_flynnos-mcp");

/// A fresh, short directory (Unix socket paths are limited to ~100 bytes).
fn dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("fsc-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// One process at a time (see tests/hub.rs: pipes and fork on macOS).
fn spawn_alone(cmd: &mut Command) -> Child {
    static SPAWN: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _g = SPAWN.lock().unwrap_or_else(|e| e.into_inner());
    cmd.spawn().unwrap()
}

/// Stops the ledger service a test started, pass or fail.
struct Hubs(PathBuf);

impl Drop for Hubs {
    fn drop(&mut self) {
        let mut p = self.0.as_os_str().to_owned();
        p.push(".mcp/hub.log");
        let log = std::fs::read_to_string(PathBuf::from(p)).unwrap_or_default();
        for pid in log
            .lines()
            .filter_map(|l| l.split("hub: pid ").nth(1))
            .filter_map(|r| r.split_whitespace().next()?.parse::<i32>().ok())
        {
            // SAFETY: kill(2) on a pid a client of this test started.
            unsafe { libc::kill(pid, libc::SIGTERM) };
        }
    }
}

/// A plain MCP client of the ledger (the desk), to look at what the doors did.
struct Desk {
    child: Child,
    stdin: Option<ChildStdin>,
    stdout: BufReader<Box<dyn Read + Send>>,
    next: u64,
}

impl Drop for Desk {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Desk {
    fn start(ledger: &Path) -> Desk {
        let mut cmd = Command::new(BIN);
        cmd.args([
            "--data",
            ledger.to_str().unwrap(),
            "--agent",
            "desk",
            "--session",
            "s-desk",
        ])
        .env_remove("FLYNNOS_AGENT")
        .env_remove("FLYNNOS_SESSION")
        .env_remove("FLYNNOS_READ_ONLY")
        .env_remove("FLYNNOS_TIME_ZONE")
        .env_remove("SSH_CONNECTION")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
        let mut child = spawn_alone(&mut cmd);
        let stdin = child.stdin.take();
        let stdout = BufReader::new(Box::new(child.stdout.take().unwrap()) as Box<dyn Read + Send>);
        let mut d = Desk {
            child,
            stdin,
            stdout,
            next: 1,
        };
        let r = d.request(
            "initialize",
            json!({"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"t","version":"1"}}),
        );
        assert_eq!(r["result"]["serverInfo"]["name"], "flynnos-mcp", "{r}");
        d.send(json!({"jsonrpc":"2.0","method":"notifications/initialized"}));
        d
    }

    fn send(&mut self, v: Value) {
        let s = self.stdin.as_mut().unwrap();
        writeln!(s, "{v}").and_then(|()| s.flush()).unwrap();
    }

    fn request(&mut self, method: &str, params: Value) -> Value {
        let id = self.next;
        self.next += 1;
        self.send(json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}));
        loop {
            let mut line = String::new();
            assert!(
                self.stdout.read_line(&mut line).unwrap() > 0,
                "the desk client closed waiting for {method}"
            );
            let v: Value = serde_json::from_str(&line).unwrap();
            if v["id"] == json!(id) {
                return v;
            }
        }
    }

    fn tool(&mut self, name: &str, args: Value) -> Value {
        let r = self.request("tools/call", json!({"name": name, "arguments": args}));
        assert!(r.get("error").is_none(), "{name}: {r}");
        r["result"]["structuredContent"].clone()
    }

    /// How many items the ledger holds.
    fn total(&mut self) -> u64 {
        let r = self.tool("find", json!({"queries":[{"count_only": true}]}));
        r["results"][0]["counts"]["total"].as_u64().unwrap()
    }

    /// The ledger's head marker (it moves with every record written).
    fn marker(&mut self) -> String {
        let r = self.tool("brief", json!({}));
        r["marker"].to_string()
    }
}

/// Run one Shortcut door as sshd would: its forced command's arguments, the
/// SSH environment, the Shortcut's input on stdin.
fn shortcut(
    ledger: &Path,
    agent: &str,
    verb: &str,
    stdin: Option<&[u8]>,
    original: Option<&str>,
) -> Output {
    let mut cmd = Command::new(BIN);
    cmd.args([
        "--data",
        ledger.to_str().unwrap(),
        "--agent",
        agent,
        "--shortcut",
        verb,
    ])
    .env_remove("FLYNNOS_AGENT")
    .env_remove("FLYNNOS_SESSION")
    .env_remove("FLYNNOS_READ_ONLY")
    .env_remove("FLYNNOS_TIME_ZONE")
    .env_remove("SSH_ORIGINAL_COMMAND")
    .env_remove("SSH_USER_AUTH")
    .env("SSH_CONNECTION", "client 50000 server 22")
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped());
    if let Some(o) = original {
        cmd.env("SSH_ORIGINAL_COMMAND", o);
    }
    let mut child = spawn_alone(&mut cmd);
    {
        let mut si = child.stdin.take().unwrap();
        if let Some(b) = stdin {
            // the door may stop reading early; that is its right
            let _ = si.write_all(b);
        }
    }
    child.wait_with_output().unwrap()
}

fn out(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn err(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

#[test]
fn card_prints_the_card_and_nothing_else_and_writes_nothing() {
    let d = dir("card");
    let ledger = d.join("l.seg");
    let _hubs = Hubs(ledger.clone());
    let mut desk = Desk::start(&ledger);
    let before = (desk.total(), desk.marker());

    for original in [None, Some(""), Some("card")] {
        let o = shortcut(&ledger, "phone-card", "card", None, original);
        assert_eq!(o.status.code(), Some(0), "{original:?}: {}", err(&o));
        assert_eq!(err(&o), "", "nothing on stderr when it works");
        let text = out(&o);
        assert!(text.ends_with('\n'), "{text:?}");
        assert_eq!(text.lines().count(), 1, "one line: {text:?}");
        let doc: Value = serde_json::from_str(text.trim_end()).unwrap();
        assert!(doc["card"].is_object(), "{doc}");
        assert_eq!(doc["card"]["card"], "flynnos-card/1", "{doc}");
    }

    // a read: the ledger did not grow
    assert_eq!((desk.total(), desk.marker()), before);
}

#[test]
fn capture_files_exactly_one_item_under_the_phone_agent() {
    let d = dir("cap");
    let ledger = d.join("l.seg");
    let _hubs = Hubs(ledger.clone());
    let mut desk = Desk::start(&ledger);
    let before = desk.total();

    let o = shortcut(
        &ledger,
        "phone-capture",
        "capture",
        Some(b"buy synthetic light bulbs\n"),
        Some("capture"),
    );
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    assert_eq!(err(&o), "");
    let id = out(&o).trim_end().to_owned();
    assert_eq!(out(&o), format!("{id}\n"), "the id and nothing else");
    assert!(id.starts_with("FT-"), "{id}");

    assert_eq!(desk.total(), before + 1, "exactly one item");
    let got = desk.tool("get", json!({"ids": [id.clone()]}));
    assert_eq!(
        got["items"][0]["fields"]["subject"], "buy synthetic light bulbs",
        "{got}"
    );
    // who wrote it: the key's own agent, never the desk
    let hist = desk.tool("get", json!({"ids": [id.clone()], "view": "history"}));
    let text = hist.to_string();
    assert!(text.contains("phone-capture"), "{text}");
    assert!(!text.contains("\"desk\""), "{text}");
}

#[test]
fn a_retry_of_the_same_line_files_once_and_prints_the_same_id() {
    let d = dir("retry");
    let ledger = d.join("l.seg");
    let _hubs = Hubs(ledger.clone());
    let mut desk = Desk::start(&ledger);
    let before = desk.total();

    let line = Some(&b"call the synthetic plumber\n"[..]);
    let a = shortcut(&ledger, "phone-capture", "capture", line, None);
    let b = shortcut(&ledger, "phone-capture", "capture", line, None);
    assert_eq!(a.status.code(), Some(0), "{}", err(&a));
    assert_eq!(b.status.code(), Some(0), "{}", err(&b));
    assert_eq!(out(&a), out(&b), "the retry is the same capture");
    assert_eq!(desk.total(), before + 1);

    // other words are another capture
    let c = shortcut(
        &ledger,
        "phone-capture",
        "capture",
        Some(&b"call the synthetic electrician\n"[..]),
        None,
    );
    assert_eq!(c.status.code(), Some(0), "{}", err(&c));
    assert_ne!(out(&a), out(&c));
    assert_eq!(desk.total(), before + 2);
}

#[test]
fn bad_input_is_refused_and_nothing_is_filed() {
    let d = dir("bad");
    let ledger = d.join("l.seg");
    let _hubs = Hubs(ledger.clone());
    let mut desk = Desk::start(&ledger);
    let (total, marker) = (desk.total(), desk.marker());

    let oversized = vec![b'x'; 5000];
    let long_line = "y".repeat(201);
    let cases: Vec<(&str, Vec<u8>)> = vec![
        ("oversized", oversized),
        ("over 200 characters", long_line.into_bytes()),
        ("multi-line", b"one\ntwo\n".to_vec()),
        ("multi-line, carriage return", b"one\rtwo".to_vec()),
        ("binary", vec![0xff, 0xfe, 0x00, 0x01, b'a']),
        ("control characters", b"a\x1b[31mred".to_vec()),
        ("empty", Vec::new()),
        ("blank", b"  \n".to_vec()),
    ];
    for (what, input) in cases {
        let o = shortcut(&ledger, "phone-capture", "capture", Some(&input), None);
        assert_eq!(o.status.code(), Some(2), "{what}: {}", err(&o));
        assert_eq!(out(&o), "", "{what}: nothing on stdout");
        assert!(err(&o).contains("nothing was filed"), "{what}: {}", err(&o));
    }
    assert_eq!((desk.total(), desk.marker()), (total, marker));
}

#[test]
fn any_other_verb_is_refused_before_the_ledger_is_touched() {
    let d = dir("verb");
    let ledger = d.join("l.seg");
    let _hubs = Hubs(ledger.clone());
    let mut desk = Desk::start(&ledger);
    let (total, marker) = (desk.total(), desk.marker());

    // what the phone's script says is only ever checked against the verb
    for original in [
        "capture",
        "brief",
        "card; id",
        "card extra",
        "sh",
        "/bin/sh -c id",
        "scp -t /tmp",
        "CARD",
    ] {
        let o = shortcut(&ledger, "phone-card", "card", None, Some(original));
        assert_eq!(o.status.code(), Some(2), "{original}: {}", err(&o));
        assert_eq!(out(&o), "", "{original}");
        assert!(err(&o).contains("only `card`"), "{original}: {}", err(&o));
    }
    for original in ["card", "find", "capture now", "capture; id"] {
        let o = shortcut(
            &ledger,
            "phone-capture",
            "capture",
            Some(&b"must not be filed\n"[..]),
            Some(original),
        );
        assert_eq!(o.status.code(), Some(2), "{original}: {}", err(&o));
        assert_eq!(out(&o), "", "{original}");
    }
    // a verb the program does not have never starts
    let o = shortcut(&ledger, "phone-x", "shell", None, None);
    assert_eq!(o.status.code(), Some(2), "{}", err(&o));
    assert!(err(&o).contains("card or capture"), "{}", err(&o));

    assert_eq!((desk.total(), desk.marker()), (total, marker));
}

#[test]
fn a_shortcut_key_takes_no_other_flags() {
    for extra in [
        &["--allow-tools", "find"][..],
        &["--http", "127.0.0.1:0"],
        &["--hub"],
        &["--blobs", "x"],
    ] {
        let mut cmd = Command::new(BIN);
        cmd.args([
            "--data",
            "x.seg",
            "--agent",
            "phone-card",
            "--shortcut",
            "card",
        ])
        .args(extra)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
        let o = cmd.output().unwrap();
        assert_eq!(o.status.code(), Some(2), "{extra:?}: {}", err(&o));
        assert!(err(&o).contains("--shortcut"), "{extra:?}: {}", err(&o));
    }
}

#[test]
fn each_verbs_door_allows_only_its_own_tool() {
    let wide = core_of(rich_schema());
    let card = wide
        .for_client(wide.cfg.clone())
        .with_door_allow(Some(Verb::Card.allow()));
    let cap = wide
        .for_client(wide.cfg.clone())
        .with_door_allow(Some(Verb::Capture.allow()));
    let who = agent("phone");
    let uri = flynnos_mcp::gate::CARD_URI;

    // the card door reads the card, and nothing else
    assert!(card.door_read(uri, &who).is_ok());
    let r = card.call(
        "apply",
        json!({"ops":[{"op":"capture","title":"x"}],"idempotency_key":"k-short-0001"})
            .as_object()
            .cloned(),
        &who,
    );
    assert_eq!(r.is_error, Some(true));
    assert_eq!(
        r.structured_content.unwrap()["error"]["code"],
        "not_permitted"
    );
    for tool in ["find", "get", "plan", "comment", "claim", "upload"] {
        let r = card.call(tool, json!({}).as_object().cloned(), &who);
        assert_eq!(
            r.structured_content.unwrap()["error"]["code"],
            "not_permitted",
            "{tool}"
        );
    }

    // the capture door files a capture, and only a capture
    let ok = cap.call(
        "apply",
        json!({"ops":[{"op":"capture","title":"one"}],"idempotency_key":"k-short-0002"})
            .as_object()
            .cloned(),
        &who,
    );
    assert_ne!(ok.is_error, Some(true), "{:?}", ok.structured_content);
    for (name, args) in [
        (
            "apply",
            json!({"ops":[{"op":"close","id":"FT-1"}],"idempotency_key":"k-short-0003"}),
        ),
        (
            "apply",
            json!({"ops":[{"op":"for_each","values":["a"],"template":{"op":"close","id":"{value}"}}],
                   "idempotency_key":"k-short-0004"}),
        ),
        ("find", json!({"queries":[{}]})),
        ("brief", json!({})),
        ("plan", json!({"ops":[{"op":"capture","title":"y"}]})),
    ] {
        let r = cap.call(name, args.as_object().cloned(), &who);
        assert_eq!(
            r.structured_content.unwrap()["error"]["code"],
            "not_permitted",
            "{name}"
        );
    }
    // it cannot read the card either
    assert!(cap.door_read(uri, &who).is_err());
}

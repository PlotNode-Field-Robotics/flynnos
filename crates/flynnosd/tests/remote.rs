//! Remote MCP end to end, on localhost only: the real `flynnosd` serving
//! `[remote]` over TCP, the owner's `flynnosd grants` commands in another
//! process, and a plain HTTP/1.1 client playing the hosted app. No tunnel,
//! no Cloudflare: the server must be safe on its own.

use std::collections::HashMap;
use std::fs;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const HOST: &str = "mcp.example";
const ISS: &str = "https://mcp.example";
const CLAUDE: &str = "https://client.example/oauth/metadata.json";
const CB: &str = "https://app.example/api/mcp/auth_callback";
const VERIFIER: &str = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
const PIN: &str = "correct horse battery";

struct Box_ {
    root: PathBuf,
    port: u16,
    /// The daemon, killed if the test fails before it stops it.
    pid: std::cell::Cell<Option<u32>>,
}

impl Drop for Box_ {
    fn drop(&mut self) {
        if let Some(pid) = self.pid.get() {
            let _ = Command::new("kill")
                .args(["-KILL", &pid.to_string()])
                .status();
        }
        let _ = fs::remove_dir_all(&self.root);
    }
}

impl Box_ {
    fn new() -> Box_ {
        let root = std::env::temp_dir().join(format!("flynnosd-remote-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("config")).unwrap();
        fs::create_dir_all(root.join("data")).unwrap();
        let free = || {
            std::net::TcpListener::bind("127.0.0.1:0")
                .unwrap()
                .local_addr()
                .unwrap()
                .port()
        };
        let (port, health) = (free(), free());
        fs::write(
            root.join("config/flynnosd.toml"),
            format!(
                r#"[log]
format = "json"
[health]
listen = "127.0.0.1:{health}"
[remote]
listen = "127.0.0.1:{port}"
public_url = "{ISS}"

[[remote.client]]
client_id = "{CLAUDE}"
name = "Claude"
agent = "claude"
redirect_uris = ["{CB}"]
scopes = ["flynnos:read", "flynnos:write"]
"#
            ),
        )
        .unwrap();
        Box_ {
            root,
            port,
            pid: std::cell::Cell::new(None),
        }
    }

    fn cmd(&self, args: &[&str]) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_flynnosd"));
        c.args(args)
            .env("HOME", &self.root)
            .env("FLYNNOS_DATA_DIR", self.root.join("data"))
            .env("FLYNNOS_CONFIG_DIR", self.root.join("config"))
            .env("FLYNNOS_LOG_DIR", self.root.join("log"))
            .env_remove("FLYNNOS_CONFIG");
        c
    }

    fn grants(&self, args: &[&str], input: &str) -> String {
        let mut all = vec!["grants"];
        all.extend_from_slice(args);
        let mut c = self
            .cmd(&all)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        c.stdin.take().unwrap().write_all(input.as_bytes()).unwrap();
        let o = c.wait_with_output().unwrap();
        let t = format!(
            "{}{}",
            String::from_utf8_lossy(&o.stdout),
            String::from_utf8_lossy(&o.stderr)
        );
        assert!(o.status.success(), "grants {args:?}: {t}");
        t
    }
}

struct Resp {
    status: u16,
    headers: HashMap<String, String>,
    body: String,
}

impl Resp {
    fn h(&self, k: &str) -> &str {
        self.headers.get(k).map_or("", String::as_str)
    }
    fn json(&self) -> serde_json::Value {
        if let Ok(v) = serde_json::from_str(&self.body) {
            return v;
        }
        // an SSE answer: the data line with the response
        self.body
            .lines()
            .filter_map(|l| l.strip_prefix("data:"))
            .filter_map(|d| serde_json::from_str::<serde_json::Value>(d.trim()).ok())
            .find(|v| v.get("id").is_some())
            .unwrap_or(serde_json::Value::Null)
    }
}

fn dechunk(b: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut i = 0;
    while let Some(p) = b[i..].windows(2).position(|w| w == b"\r\n") {
        let line = std::str::from_utf8(&b[i..i + p]).unwrap_or("0");
        let n = usize::from_str_radix(line.split(';').next().unwrap().trim(), 16).unwrap_or(0);
        i += p + 2;
        if n == 0 || i + n > b.len() {
            break;
        }
        out.extend_from_slice(&b[i..i + n]);
        i += n + 2;
    }
    out
}

fn http(port: u16, method: &str, path: &str, headers: &[(&str, &str)], body: &str) -> Resp {
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    let mut req = format!(
        "{method} {path} HTTP/1.1\r\nHost: {HOST}\r\nConnection: close\r\nContent-Length: {}\r\n",
        body.len()
    );
    for (k, v) in headers {
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    req.push_str("\r\n");
    req.push_str(body);
    s.write_all(req.as_bytes()).unwrap();
    let mut raw = Vec::new();
    let _ = s.read_to_end(&mut raw);
    let split = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .expect("a full response");
    let head = String::from_utf8_lossy(&raw[..split]).into_owned();
    let mut lines = head.split("\r\n");
    let status: u16 = lines
        .next()
        .unwrap()
        .split(' ')
        .nth(1)
        .unwrap()
        .parse()
        .unwrap();
    let headers: HashMap<String, String> = lines
        .filter_map(|l| l.split_once(':'))
        .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_string()))
        .collect();
    let mut body = raw[split + 4..].to_vec();
    if headers
        .get("transfer-encoding")
        .is_some_and(|v| v.contains("chunked"))
    {
        body = dechunk(&body);
    }
    Resp {
        status,
        headers,
        body: String::from_utf8_lossy(&body).into_owned(),
    }
}

fn pct(s: &str) -> String {
    s.bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}

fn s256(v: &str) -> String {
    let h = disc_sha256::sha256(v.as_bytes());
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut o = String::new();
    for c in h.chunks(3) {
        let b = [c[0], *c.get(1).unwrap_or(&0), *c.get(2).unwrap_or(&0)];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for i in 0..=c.len() {
            o.push(A[((n >> (18 - 6 * i)) & 63) as usize] as char);
        }
    }
    o
}

fn wait_up(port: u16, d: &mut Child) {
    let end = Instant::now() + Duration::from_secs(30);
    while Instant::now() < end {
        if let Some(s) = d.try_wait().unwrap() {
            panic!("the daemon exited: {s:?}");
        }
        if TcpStream::connect(("127.0.0.1", port)).is_ok() {
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("remote endpoint did not come up");
}

fn mcp(port: u16, token: &str, msg: serde_json::Value) -> Resp {
    http(
        port,
        "POST",
        "/mcp",
        &[
            ("Authorization", &format!("Bearer {token}")),
            ("Content-Type", "application/json"),
            ("Accept", "application/json, text/event-stream"),
        ],
        &msg.to_string(),
    )
}

#[test]
fn remote_mcp_end_to_end_on_localhost() {
    let b = Box_::new();
    // the owner sets the PIN before the service starts
    let out = b.grants(&["set-pin"], &format!("{PIN}\n{PIN}\n"));
    assert!(out.contains("PIN set"), "{out}");
    assert!(!out.contains(PIN));
    let mut d = b
        .cmd(&["run"])
        .stdin(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    b.pid.set(Some(d.id()));
    wait_up(b.port, &mut d);
    let port = b.port;

    // a client that never finishes its headers is cut off (slowloris): opened
    // here and timed on its own thread, so the wait runs beside the rest
    let mut slow = TcpStream::connect(("127.0.0.1", port)).unwrap();
    slow.set_read_timeout(Some(Duration::from_secs(30)))
        .unwrap();
    slow.write_all(
        b"GET /.well-known/oauth-authorization-server HTTP/1.1\r\nHost: mcp.example\r\n",
    )
    .unwrap();
    let started = Instant::now();
    let slow = std::thread::spawn(move || {
        let mut buf = [0u8; 256];
        let n = slow.read(&mut buf).unwrap_or(0);
        (n, started.elapsed())
    });

    // discovery
    let r = mcp(port, "fos_at_nope", serde_json::json!({}));
    assert_eq!(r.status, 401);
    assert!(
        r.h("www-authenticate").contains("resource_metadata="),
        "{:?}",
        r.headers
    );
    let m = http(
        port,
        "GET",
        "/.well-known/oauth-protected-resource/mcp",
        &[],
        "",
    )
    .json();
    assert_eq!(m["authorization_servers"][0], ISS);
    let a = http(
        port,
        "GET",
        "/.well-known/oauth-authorization-server",
        &[],
        "",
    )
    .json();
    assert_eq!(a["issuer"], ISS);

    // consent
    let path = format!(
        "/authorize?response_type=code&client_id={}&redirect_uri={}&code_challenge={}&code_challenge_method=S256&resource={}&scope={}&state=s1",
        pct(CLAUDE),
        pct(CB),
        s256(VERIFIER),
        pct(&format!("{ISS}/mcp")),
        pct("flynnos:read flynnos:write")
    );
    let page = http(port, "GET", &path, &[], "");
    assert_eq!(page.status, 200, "{}", page.body);
    let cookie = page.h("set-cookie").split(';').next().unwrap().to_string();
    let id = page
        .body
        .split("name=\"id\" value=\"")
        .nth(1)
        .unwrap()
        .split('"')
        .next()
        .unwrap()
        .to_string();
    let form = |pin: &str| {
        format!(
            "id={id}&decision=approve&scope=flynnos%3Aread&scope=flynnos%3Awrite&label=main&pin={}",
            pct(pin)
        )
    };
    let hdr = [
        ("Origin", ISS),
        ("Cookie", cookie.as_str()),
        ("Content-Type", "application/x-www-form-urlencoded"),
    ];
    let wrong = http(
        port,
        "POST",
        "/authorize/confirm",
        &hdr,
        &form("not the pin"),
    );
    assert_eq!(wrong.status, 200);
    assert!(wrong.body.contains("wrong PIN"));
    let ok = http(port, "POST", "/authorize/confirm", &hdr, &form(PIN));
    assert_eq!(ok.status, 303, "{}", ok.body);
    let loc = ok.h("location").to_string();
    assert!(loc.starts_with(CB) && loc.contains("state=s1"), "{loc}");
    let code = loc
        .split("code=")
        .nth(1)
        .unwrap()
        .split('&')
        .next()
        .unwrap();

    // tokens
    let t = http(
        port,
        "POST",
        "/token",
        &[("Content-Type", "application/x-www-form-urlencoded")],
        &format!(
            "grant_type=authorization_code&code={code}&redirect_uri={}&code_verifier={VERIFIER}&client_id={}&resource={}",
            pct(CB),
            pct(CLAUDE),
            pct(&format!("{ISS}/mcp"))
        ),
    );
    assert_eq!(t.status, 200, "{}", t.body);
    let t = t.json();
    let at = t["access_token"].as_str().unwrap().to_string();

    // MCP as remote-claude
    let init = mcp(
        port,
        &at,
        serde_json::json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"t","version":"1"}}}),
    );
    assert_eq!(init.status, 200, "{}", init.body);
    let list = mcp(
        port,
        &at,
        serde_json::json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
    );
    let names = list.json()["result"]["tools"].to_string();
    assert!(names.contains("\"apply\""), "{names}");
    let brief = mcp(
        port,
        &at,
        serde_json::json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"brief","arguments":{}}}),
    );
    assert_eq!(brief.json()["result"]["isError"], false, "{}", brief.body);

    // a remote write: plan, then apply, as remote-claude
    let call = |tok: &str, id: u32, name: &str, args: serde_json::Value| {
        mcp(
            port,
            tok,
            serde_json::json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":name,"arguments":args}}),
        )
        .json()["result"]
            .clone()
    };
    let plan = call(
        &at,
        10,
        "plan",
        serde_json::json!({"ops":[{"op":"create","kind":"task","fields":{"subject":"From afar"}}]}),
    );
    let plan_id = plan["structuredContent"]["plan_id"].clone();
    assert!(plan_id.is_string(), "{plan}");
    let applied = call(
        &at,
        11,
        "apply",
        serde_json::json!({"plan_id": plan_id, "idempotency_key": "key-e2e-0001"}),
    );
    assert_eq!(applied["isError"], false, "{applied}");

    // a file through the connector: upload stores it, and the readers of
    // stored files (resources/read here, tv with a file) find it in the same
    // blob store, not "this server has no blob store" (FT-756)
    let text = "synthetic file for the remote blob store";
    let b64 = flynnos_mcp::blobs::base64_encode(text.as_bytes());
    let up = call(
        &at,
        15,
        "upload",
        serde_json::json!({"files":[{"base64": b64, "filename": "note.txt"}], "idempotency_key": "key-e2e-blob1"}),
    );
    assert_eq!(up["isError"], false, "{up}");
    let blob = up["structuredContent"]["data"]["blobs"][0]["blob"]
        .as_str()
        .unwrap_or_else(|| panic!("no blob id: {up}"))
        .to_string();
    let hex = blob.strip_prefix("blob:sha256:").unwrap();
    let read = mcp(
        port,
        &at,
        serde_json::json!({"jsonrpc":"2.0","id":16,"method":"resources/read","params":{"uri": format!("flynn://blob/sha256:{hex}")}}),
    )
    .json();
    assert_eq!(read["result"]["contents"][0]["blob"], b64, "{read}");

    // a refresh-token exchange: a new pair
    let n = http(
        port,
        "POST",
        "/token",
        &[("Content-Type", "application/x-www-form-urlencoded")],
        &format!(
            "grant_type=refresh_token&refresh_token={}&client_id={}",
            t["refresh_token"].as_str().unwrap(),
            pct(CLAUDE)
        ),
    );
    assert_eq!(n.status, 200, "{}", n.body);
    let n = n.json();
    let at2 = n["access_token"].as_str().unwrap().to_string();
    assert_ne!(at2, at);

    // the owner narrows the client in the config: it applies without a restart
    let cfg = b.root.join("config/flynnosd.toml");
    let text = fs::read_to_string(&cfg).unwrap();
    fs::write(
        &cfg,
        text.replace(
            r#"scopes = ["flynnos:read", "flynnos:write"]"#,
            r#"scopes = ["flynnos:read"]"#,
        ),
    )
    .unwrap();
    let end = Instant::now() + Duration::from_secs(30);
    loop {
        let list = mcp(
            port,
            &at2,
            serde_json::json!({"jsonrpc":"2.0","id":12,"method":"tools/list"}),
        );
        if !list.json()["result"]["tools"]
            .to_string()
            .contains("\"apply\"")
        {
            break;
        }
        assert!(
            Instant::now() < end,
            "the narrowed config was not picked up"
        );
        std::thread::sleep(Duration::from_millis(250));
    }
    let refused = call(
        &at2,
        13,
        "apply",
        serde_json::json!({"ops":[{"op":"capture","subject":"x"}], "idempotency_key": "key-e2e-0002"}),
    );
    assert_eq!(refused["isError"], true, "{refused}");

    // RFC 7009: the client revokes its access token
    let rv = http(
        port,
        "POST",
        "/revoke",
        &[("Content-Type", "application/x-www-form-urlencoded")],
        &format!("token={at2}&client_id={}", pct(CLAUDE)),
    );
    assert_eq!(rv.status, 200);
    let r = mcp(
        port,
        &at2,
        serde_json::json!({"jsonrpc":"2.0","id":14,"method":"tools/list"}),
    );
    assert_eq!(r.status, 401, "a revoked access token is refused at once");

    // the owner sees the grant from the shell and revokes it: instant
    let list = b.grants(&["list"], "");
    assert!(
        list.contains("remote-claude") && list.contains("live"),
        "{list}"
    );
    let gid = list
        .split_whitespace()
        .find(|w| w.starts_with('g') && w.len() == 13)
        .unwrap()
        .to_string();
    let out = b.grants(&["revoke", &gid], "");
    assert!(out.contains("revoked 1"), "{out}");
    let r = mcp(
        port,
        &at,
        serde_json::json!({"jsonrpc":"2.0","id":4,"method":"tools/list"}),
    );
    assert_eq!(r.status, 401, "revocation from the shell is instant");

    // the client that never finished its headers (opened above) was cut off
    let (n, waited) = slow.join().unwrap();
    assert!(
        waited < Duration::from_secs(25) && waited >= Duration::from_secs(5),
        "closed after {waited:?} with {n} bytes"
    );

    // stop
    assert!(
        Command::new("kill")
            .args(["-TERM", &d.id().to_string()])
            .status()
            .unwrap()
            .success()
    );
    let end = Instant::now() + Duration::from_secs(20);
    let st = loop {
        if let Some(s) = d.try_wait().unwrap() {
            b.pid.set(None);
            break s;
        }
        assert!(Instant::now() < end, "daemon did not stop");
        std::thread::sleep(Duration::from_millis(50));
    };
    let mut log = String::new();
    d.stderr.take().unwrap().read_to_string(&mut log).unwrap();
    assert!(st.success(), "{st:?}\n{log}");
    assert!(log.contains("remote mcp up"), "{log}");
    for secret in [PIN, at.as_str(), t["refresh_token"].as_str().unwrap(), code] {
        assert!(!log.contains(secret), "a secret in the service log");
    }
}

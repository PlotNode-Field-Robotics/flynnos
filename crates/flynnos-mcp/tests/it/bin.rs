//! Runs the real `flynnos-mcp` binary: configuration refusals exit with code 2
//! before anything listens, and the HTTP server enforces the bearer token and
//! the Host and Origin lists.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::process::{Child, Command, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_flynnos-mcp");

fn cmd(args: &[&str]) -> Command {
    let mut c = Command::new(BIN);
    c.args(args)
        .env_remove("FLYNNOS_AGENT")
        .env_remove("FLYNNOS_SESSION")
        .env_remove("FLYNNOS_READ_ONLY")
        .stdin(Stdio::null());
    c
}

/// Run to completion and return the output. A server that should have been
/// refused would keep listening, so it is killed after a few seconds and its
/// exit code is then `None`, which no assertion here accepts.
fn finish(c: Command) -> std::process::Output {
    finish_within(c, std::time::Duration::from_secs(5))
}

fn finish_within(mut c: Command, limit: std::time::Duration) -> std::process::Output {
    let mut child = c
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let start = std::time::Instant::now();
    while child.try_wait().unwrap().is_none() {
        if start.elapsed() > limit {
            let _ = child.kill();
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    child.wait_with_output().unwrap()
}

/// Run to completion and return (exit code, stderr).
fn refused(args: &[&str]) -> (Option<i32>, String) {
    let o = finish(cmd(args));
    (o.status.code(), String::from_utf8_lossy(&o.stderr).into())
}

#[test]
fn bad_configuration_exits_2() {
    for (args, msg) in [
        (&["--bogus"][..], "unknown argument"),
        (&["--agent", "bad name"], "--agent must be"),
        (&["--agent", ""], "--agent must be"),
        (&["--session", "no/slash"], "--session must be"),
        (&["--read-only", "maybe"], "must be true or false"),
        (&["--http"], "needs a value"),
        (&["--http", "0.0.0.0:0"], "without --http-token-env"),
        (
            &[
                "--http",
                "127.0.0.1:0",
                "--http-token-env",
                "FLYNN_UNSET_TOKEN_VAR",
            ],
            "is not set",
        ),
    ] {
        let (code, err) = refused(args);
        assert_eq!(code, Some(2), "{args:?}: {err}");
        assert!(err.contains(msg), "{args:?}: {err}");
    }
}

#[test]
fn non_loopback_without_allowed_host_exits_2() {
    let mut c = cmd(&["--http", "0.0.0.0:0", "--http-token-env", "FLYNN_T"]);
    c.env("FLYNN_T", "x");
    let o = finish(c);
    assert_eq!(o.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&o.stderr).contains("--allowed-host"));
}

#[test]
fn help_exits_0_with_usage() {
    let o = finish(cmd(&["--help"]));
    assert_eq!(o.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&o.stdout).starts_with("flynnos-mcp [--data FILE]"));
}

#[test]
fn bad_agent_in_env_exits_2() {
    let mut c = cmd(&[]);
    c.env("FLYNNOS_AGENT", "bad name");
    let o = finish(c);
    assert_eq!(o.status.code(), Some(2));
}

struct Server {
    child: Child,
    port: u16,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn start(extra: &[&str], token: Option<&str>) -> Server {
    let mut args = vec!["--http", "127.0.0.1:0"];
    args.extend_from_slice(extra);
    let mut c = cmd(&args);
    if let Some(t) = token {
        c.env("FLYNN_TEST_TOKEN", t);
    }
    let mut child = c
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut line = String::new();
    BufReader::new(child.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    let v: serde_json::Value = serde_json::from_str(&line).expect("startup line");
    let url = v["mcp"].as_str().unwrap();
    let port = url
        .rsplit(':')
        .next()
        .unwrap()
        .split('/')
        .next()
        .unwrap()
        .parse()
        .unwrap();
    Server { child, port }
}

/// POST an initialize-shaped body and return the status code.
fn post(s: &Server, headers: &[(&str, &str)]) -> u16 {
    let body = r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#;
    let mut req = format!(
        "POST /mcp HTTP/1.1\r\nConnection: close\r\nContent-Type: application/json\r\nAccept: application/json, text/event-stream\r\nContent-Length: {}\r\n",
        body.len()
    );
    if !headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("host")) {
        req.push_str(&format!("Host: 127.0.0.1:{}\r\n", s.port));
    }
    for (k, v) in headers {
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    req.push_str("\r\n");
    req.push_str(body);
    let mut t = TcpStream::connect(("127.0.0.1", s.port)).unwrap();
    t.write_all(req.as_bytes()).unwrap();
    let mut out = String::new();
    let _ = t.read_to_string(&mut out);
    out.split_whitespace().nth(1).unwrap().parse().unwrap()
}

#[test]
fn bearer_token_is_enforced() {
    let s = start(&["--http-token-env", "FLYNN_TEST_TOKEN"], Some("s3cret"));
    assert_eq!(post(&s, &[]), 401);
    assert_eq!(post(&s, &[("Authorization", "Bearer wrong")]), 401);
    assert_eq!(post(&s, &[("Authorization", "Bearer s3cre")]), 401);
    assert_eq!(post(&s, &[("Authorization", "Bearer s3crett")]), 401);
    assert_eq!(post(&s, &[("Authorization", "")]), 401);
    assert_eq!(post(&s, &[("Authorization", "s3cret")]), 401);
    let ok = post(&s, &[("Authorization", "Bearer s3cret")]);
    assert_ne!(ok, 401, "the right token must get past the check");
}

#[test]
fn no_token_configured_means_no_check() {
    let s = start(&[], None);
    assert_ne!(post(&s, &[]), 401);
}

#[test]
fn host_and_origin_are_refused_when_not_listed() {
    let s = start(&["--allowed-host", "mcp.example"], None);
    assert_eq!(post(&s, &[("Host", "evil.example")]), 403);
    assert_ne!(post(&s, &[("Host", "mcp.example")]), 403);
    // loopback pages may call a loopback server; other origins may not
    let s = start(&[], None);
    assert_eq!(post(&s, &[("Origin", "https://evil.example")]), 403);
    assert_ne!(post(&s, &[("Origin", "http://localhost:3000")]), 403);
    let s = start(&["--allowed-origin", "https://app.example"], None);
    assert_eq!(post(&s, &[("Origin", "http://localhost:3000")]), 403);
    assert_ne!(post(&s, &[("Origin", "https://app.example")]), 403);
}

#[test]
fn a_ledger_in_a_running_flynnosd_data_dir_is_refused() {
    let dir = std::env::temp_dir().join(format!("flynnos-mcp-datadir-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    // flynnosd holds its data-dir lock
    let held = flynnos_platform::DataLock::acquire(&dir).unwrap();
    let ledger = dir.join("disc.seg");
    // the client waits a few seconds for flynnosd's socket (it may be
    // starting), then says why it gave up
    let mut client = cmd(&["--data", ledger.to_str().unwrap(), "--agent", "a"]);
    client.env("FLYNNOS_TEST_BUSY_PATIENCE_MS", "1000");
    let o = finish_within(client, std::time::Duration::from_secs(30));
    let err = String::from_utf8_lossy(&o.stderr);
    assert_eq!(o.status.code(), Some(2), "{err}");
    assert!(err.contains("flynnosd data dir"), "{err}");
    drop(held);
    let _ = std::fs::remove_dir_all(&dir);
}

/// R7, Stage 0 bridge (12-06): a data dir this user cannot open must end with
/// a clear, actionable message on stderr and a non-zero exit, not an
/// unexplained exit that a client shows as "Connection closed". A true
/// cross-user dir cannot be made on a runner, so the dir is chmod 000 (and the
/// test does nothing as root, which ignores the mode).
#[test]
fn an_inaccessible_data_dir_is_refused_with_a_clear_message() {
    use std::os::unix::fs::PermissionsExt;
    // SAFETY: geteuid has no preconditions and cannot fail.
    if unsafe { libc::geteuid() } == 0 {
        eprintln!("skipped: running as root, which ignores directory modes");
        return;
    }
    let dir = std::env::temp_dir().join(format!("flynnos-mcp-noaccess-{}", std::process::id()));
    let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o000)).unwrap();
    let ledger = dir.join("disc.seg");
    let o = finish(cmd(&["--data", ledger.to_str().unwrap(), "--agent", "a"]));
    // restore before asserting so a failure still cleans up
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    let err = String::from_utf8_lossy(&o.stderr).into_owned();
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(o.status.code(), Some(2), "{err}");
    assert!(
        err.contains(dir.to_str().unwrap()),
        "names the data dir: {err}"
    );
    assert!(err.contains("Permission denied"), "{err}");
    assert!(err.contains("service user"), "says what to do: {err}");
    assert!(err.contains("dedicated key"), "says what to do: {err}");
}

/// FT-1486 (MCPBR-11): `--http` over a ledger reads the data dir's brief
/// settings and keeps sessions, as the hub does.
#[test]
fn http_over_a_ledger_serves_the_configured_brief() {
    let dir = std::env::temp_dir().join(format!("flynnos-mcp-http-brief-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("sextant")).unwrap();
    let file = flynnos_mcp::brief_cfg::BriefFile {
        goal: "synthetic goal".into(),
        ..Default::default()
    };
    std::fs::write(
        dir.join("sextant").join(flynnos_mcp::brief_cfg::BRIEF_FILE),
        file.to_json(),
    )
    .unwrap();
    let ledger = dir.join("ledger.seg");
    seed_safety_rule(&ledger);
    let s = start(&["--data", ledger.to_str().unwrap()], None);
    let body = r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"brief","arguments":{}}}"#;
    let mut t = TcpStream::connect(("127.0.0.1", s.port)).unwrap();
    // over HTTP a caller names itself with a header; without one there is no
    // session
    write!(
        t,
        "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nConnection: close\r\nContent-Type: application/json\r\nAccept: application/json, text/event-stream\r\nx-flynnos-agent: desk-a\r\nContent-Length: {}\r\n\r\n{body}",
        s.port,
        body.len()
    )
    .unwrap();
    let mut out = String::new();
    t.read_to_string(&mut out).unwrap();
    drop(s);
    let _ = std::fs::remove_dir_all(&dir);
    let reply = dechunk(&out);
    let data = reply
        .lines()
        .filter_map(|l| l.strip_prefix("data:"))
        .find_map(|d| serde_json::from_str::<serde_json::Value>(d.trim()).ok())
        .unwrap_or_else(|| panic!("no JSON event: {out}"));
    let brief = &data["result"]["structuredContent"];
    assert_eq!(brief["goal"], "synthetic goal", "{out}");
    let session = brief["session"].as_str().unwrap_or_default();
    assert!(session.starts_with("s-1-"), "{out}");
    let rule = &brief["rules"][0];
    assert_eq!(rule["str"], "safety", "{out}");
    assert_eq!(rule["text"], "Never touch the test pump.", "{out}");
}

/// Accepts the one synthetic owner proof [`seed_safety_rule`] sends.
struct SeedOwner;
impl flynnos_tron::OwnerVerifier for SeedOwner {
    fn verify(&self, session: &str, p: &flynnos_tron::OwnerProof) -> bool {
        p.signed == session.as_bytes()
    }
}

/// Writes one synthetic safety rule record into a new ledger file and has the
/// owner confirm it (only a confirmed rule is served), then lets the file go
/// so the binary can open it (FT-1791).
fn seed_safety_rule(ledger: &std::path::Path) {
    use disc_store_file::{FileStore, Recovery, SyncPolicy};
    use flynnos_items::store::{CounterRng, ManualClock};
    let zone = flynnos_platform::HomeZone::default();
    let tron = flynnos_tron::Tron::boot(
        FileStore::open(ledger, SyncPolicy::Always, Recovery::Refuse).unwrap(),
        flynnos_mcp::default_plugins(&zone).unwrap(),
        flynnos_tron::TronConfig {
            owner_verifier: Some(std::sync::Arc::new(SeedOwner)),
            ..Default::default()
        },
        std::sync::Arc::new(ManualClock::new(1_796_472_000_000)),
        std::sync::Arc::new(CounterRng::default()),
    )
    .unwrap();
    let tron = std::sync::Arc::new(tron);
    let core = flynnos_mcp::Core::new(
        tron.clone(),
        flynnos_mcp::Config {
            read_only: false,
            human: false,
            default_actor: None,
            time_zone: zone,
        },
    );
    let who = crate::common::agent("setup");
    let call = |name: &str, args: serde_json::Value| {
        let r = core.call(name, args.as_object().cloned(), &who);
        assert_ne!(r.is_error, Some(true), "{:?}", r.structured_content);
        r.structured_content.unwrap()
    };
    let plan = call(
        "plan",
        serde_json::json!({"ops":[{"op":"create","kind":"rule","fields":{
            "code":"RULE-S-01","group":"S","text":"Never touch the test pump.",
            "strength":"safety","scope":"all","decisions":["F-069.3"]}}]}),
    );
    call(
        "apply",
        serde_json::json!({"plan_id": plan["plan_id"], "idempotency_key": "k-seed-0001"}),
    );
    let cli = flynnos_tron::Principal::cli("owner-cli", "cli-1");
    let proof = flynnos_tron::OwnerProof {
        key_id: "owner-key".into(),
        signed: b"cli-1".to_vec(),
        signature: b"ok".to_vec(),
    };
    let owner = tron.owner(&cli, &proof).expect("a valid owner proof");
    let confirm = serde_json::json!([{"op":"confirm","id":"RL-1","note":"chat: yes"}]);
    let plan = tron
        .plan(&owner, &confirm, None)
        .map_err(|r| format!("{:?}", r.problems))
        .expect("the confirm plans");
    let done = tron.apply(&owner, plan.n, "k-seed-0002");
    assert!(
        matches!(done, Ok(flynnos_tron::Done::Applied(_))),
        "not confirmed"
    );
}

/// The body of a chunked HTTP response, joined.
fn dechunk(response: &str) -> String {
    let (head, mut rest) = response.split_once("\r\n\r\n").expect("a header block");
    if !head
        .to_ascii_lowercase()
        .contains("transfer-encoding: chunked")
    {
        return rest.to_owned();
    }
    let mut body = Vec::new();
    while let Some((size, tail)) = rest.split_once("\r\n") {
        let n = usize::from_str_radix(size.trim(), 16).expect("a chunk size");
        if n == 0 {
            break;
        }
        body.extend_from_slice(&tail.as_bytes()[..n]);
        rest = std::str::from_utf8(&tail.as_bytes()[n..])
            .expect("a chunk boundary")
            .trim_start_matches("\r\n");
    }
    String::from_utf8(body).expect("UTF-8 body")
}

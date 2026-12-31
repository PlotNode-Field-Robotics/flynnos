//! `flynnosd owner …` end to end: the real binary talks to the real running
//! service. The tests are not root, so they build with the `test-owner-uid`
//! feature (a dev-dependency of this crate) and name their own uid in
//! `FLYNNOS_TEST_OWNER_UID`; a release binary has no such switch.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

struct Box_ {
    root: PathBuf,
    daemon: Option<Child>,
    /// The Portal listener's port, read from the service's log once it is up.
    portal_port: Option<u16>,
}

fn text(o: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

/// The refusal tests need a caller that is not root; a root test run (some
/// containers) skips them.
fn running_as_root() -> bool {
    flynnos_mcp::hub::euid() == 0
}

fn uid() -> String {
    flynnos_mcp::hub::euid().to_string()
}

impl Box_ {
    fn new(name: &str) -> Box_ {
        let root = std::env::temp_dir().join(format!("fo-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("data")).unwrap();
        fs::create_dir_all(root.join("config")).unwrap();
        // Port 0: the service binds a free port itself and logs which one.
        // Picking a "free" port here and handing it over raced: the port is
        // free again between this test closing it and the service binding
        // it, and on Linux the next pick (the Portal's) or another test can
        // take it, so the service could not listen and exited.
        fs::write(
            root.join("config/flynnosd.toml"),
            "[log]\nformat = \"json\"\n[health]\nlisten = \"127.0.0.1:0\"\n",
        )
        .unwrap();
        Box_ {
            root,
            daemon: None,
            portal_port: None,
        }
    }
    fn cmd(&self, args: &[&str], owner_uid: Option<&str>) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_flynnosd"));
        c.args(args)
            .env("HOME", &self.root)
            .env("FLYNNOS_DATA_DIR", self.root.join("data"))
            .env("FLYNNOS_CONFIG_DIR", self.root.join("config"))
            .env("FLYNNOS_LOG_DIR", self.root.join("log"))
            .env_remove("FLYNNOS_CONFIG")
            .env_remove("FLYNNOS_TEST_OWNER_UID")
            .stdin(Stdio::null());
        if let Some(u) = owner_uid {
            c.env("FLYNNOS_TEST_OWNER_UID", u);
        }
        c
    }
    // keep the names short: a unix socket path may be at most 103 bytes on macOS
    /// Start the service and wait for its `ready` log line (written once
    /// every listener is bound). A service that exits, or is not ready in
    /// time, fails the test with its log.
    fn start(&mut self, owner_uid: Option<&str>) {
        let log = self.root.join("daemon.log");
        let daemon = self.daemon.insert(
            self.cmd(&["run"], owner_uid)
                .stdout(Stdio::null())
                .stderr(fs::File::create(&log).unwrap())
                .spawn()
                .unwrap(),
        );
        let end = Instant::now() + Duration::from_secs(30);
        loop {
            let lines = fs::read_to_string(&log).unwrap_or_default();
            if lines.lines().any(|l| l.contains("\"msg\":\"ready\"")) {
                self.portal_port = lines
                    .lines()
                    .find(|l| l.contains("\"msg\":\"portal api up\""))
                    .map(port_of);
                assert!(self.sock().exists(), "ready without the owner socket");
                return;
            }
            if let Some(st) = daemon.try_wait().unwrap() {
                panic!("the service exited ({st}) before it was ready:\n{lines}");
            }
            if Instant::now() > end {
                panic!("the service did not come up:\n{lines}");
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    fn sock(&self) -> PathBuf {
        self.root.join("data/disc.seg.mcp/owner.sock")
    }
    fn owner(&self, args: &[&str], u: Option<&str>) -> Output {
        let mut a = vec!["owner"];
        a.extend_from_slice(args);
        self.cmd(&a, u).output().unwrap()
    }
}

/// The port in a JSON log line's `"listen":"127.0.0.1:PORT"`.
fn port_of(line: &str) -> u16 {
    let at = line.find("\"listen\":\"").expect("a listen field") + "\"listen\":\"".len();
    let addr = &line[at..at + line[at..].find('"').unwrap()];
    addr.rsplit(':').next().unwrap().parse().unwrap()
}

impl Drop for Box_ {
    fn drop(&mut self) {
        if let Some(d) = &mut self.daemon {
            let _ = d.kill();
            let _ = d.wait();
        }
        let _ = fs::remove_dir_all(&self.root);
    }
}

#[test]
fn a_non_root_caller_is_refused_before_any_socket_is_touched() {
    if running_as_root() {
        return;
    }
    let b = Box_::new("nonroot");
    let o = b.owner(&["add-category", "saw", "S.A.W."], None);
    assert_eq!(o.status.code(), Some(1));
    assert!(text(&o).contains("local root only"), "{}", text(&o));
}

#[test]
fn no_service_running_says_so() {
    let b = Box_::new("nosvc");
    let o = b.owner(&["add-category", "saw", "S.A.W."], Some(&uid()));
    assert_eq!(o.status.code(), Some(1));
    assert!(text(&o).contains("is flynnosd running"), "{}", text(&o));
}

#[test]
fn the_service_refuses_a_peer_that_is_not_root() {
    if running_as_root() {
        return;
    }
    let mut b = Box_::new("refuse");
    // the service knows no test uid: the peer (this user) is not root
    b.start(None);
    let o = b.owner(&["add-category", "saw", "S.A.W."], Some(&uid()));
    assert_eq!(o.status.code(), Some(1));
    assert!(text(&o).contains("not_permitted"), "{}", text(&o));
    assert!(text(&o).contains("local root only"), "{}", text(&o));
}

#[test]
fn owner_adds_top_level_categories_and_it_is_recorded() {
    let mut b = Box_::new("adds");
    let u = uid();
    b.start(Some(&u));
    let mode = fs::metadata(b.sock()).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);

    let o = b.owner(&["add-category", "saw", "S.A.W."], Some(&u));
    assert!(o.status.success(), "{}", text(&o));
    assert!(text(&o).contains("created: CAT-"), "{}", text(&o));

    // twice is refused by the rules, not by this command
    let o = b.owner(&["add-category", "saw", "S.A.W."], Some(&u));
    assert_eq!(o.status.code(), Some(1));

    // the general form, a file of ops
    let ops = b.root.join("ops.json");
    fs::write(
        &ops,
        r#"{"ops":[{"op":"add_category","code":"solar","label":"Solar"},{"op":"add_category","code":"home","label":"Home"}]}"#,
    )
    .unwrap();
    let o = b.owner(&["apply", ops.to_str().unwrap()], Some(&u));
    assert!(o.status.success(), "{}", text(&o));
    assert!(text(&o).contains("applied 2 op(s)"), "{}", text(&o));

    // a bad op writes nothing and says why
    fs::write(
        &ops,
        r#"[{"op":"add_category","code":"Bad Code","label":"x"}]"#,
    )
    .unwrap();
    let o = b.owner(&["apply", ops.to_str().unwrap()], Some(&u));
    assert_eq!(o.status.code(), Some(1));

    // the ledger names the owner, the channel and the proof kind
    let ledger = fs::read(b.root.join("data/disc.seg")).unwrap();
    let hay = String::from_utf8_lossy(&ledger);
    assert!(
        hay.contains("cli:local-root:"),
        "no proof kind in the ledger"
    );
    assert!(hay.contains("S.A.W."));
    assert!(hay.contains("\"solar\""));
}

/// FT-2023: the backfill over the real socket. Updates written before what
/// they name exists have no links; counting writes nothing, `apply` goes in
/// batches of 100, and a second run finds nothing to do.
#[test]
fn the_backfill_counts_then_links_in_batches_and_says_what_it_capped() {
    if running_as_root() {
        return;
    }
    let mut b = Box_::new("backfill");
    let u = uid();
    b.start(Some(&u));
    let ops = b.root.join("ops.json");
    let apply = |list: Vec<String>| {
        fs::write(&ops, format!("[{}]", list.join(","))).unwrap();
        let o = b.owner(&["apply", ops.to_str().unwrap()], Some(&u));
        assert!(o.status.success(), "{}", text(&o));
    };
    // three updates naming 45 tickets there are none of yet: 40 links each
    let named: Vec<String> = (1..=45).map(|n| format!("FT-{n}")).collect();
    let named = named.join(" ");
    apply(
        (0..3)
            .map(|n| {
                format!(
                    r#"{{"op":"create","kind":"status_update","fields":{{"title":"Synthetic {n}","body":"{named}"}}}}"#
                )
            })
            .collect(),
    );
    apply(
        (1..=45)
            .map(|n| {
                format!(
                    r#"{{"op":"create","kind":"task","fields":{{"subject":"synthetic job {n}"}}}}"#
                )
            })
            .collect(),
    );

    let run = |args: &[&str]| {
        let o = b.owner(args, Some(&u));
        assert!(o.status.success(), "{}", text(&o));
        text(&o)
    };
    let capped = "SU-1 names 45 items; only the first 40 are linked";
    let count = run(&["backfill-status-links"]);
    assert!(count.contains(capped), "{count}");
    assert!(
        count.contains("120 link(s) missing on 3 item(s)"),
        "{count}"
    );

    let made = run(&["backfill-status-links", "apply"]);
    assert_eq!(made.matches(capped).count(), 1, "{made}");
    assert!(
        made.contains("batch 1: 100 link(s) made, 20 to go"),
        "{made}"
    );
    assert!(made.contains("batch 2: 20 link(s) made, 0 to go"), "{made}");
    assert!(made.contains("done: 120 link(s) made"), "{made}");

    let again = run(&["backfill-status-links", "apply"]);
    assert!(again.contains("done: 0 link(s) made"), "{again}");
}

#[test]
fn a_faked_answer_cannot_put_control_codes_on_the_screen() {
    use std::io::{BufRead, BufReader, Write};
    let b = Box_::new("fake");
    let dir = b.root.join("data/disc.seg.mcp");
    fs::create_dir_all(&dir).unwrap();
    let l = std::os::unix::net::UnixListener::bind(dir.join("owner.sock")).unwrap();
    let t = std::thread::spawn(move || {
        let (mut s, _) = l.accept().unwrap();
        let mut line = String::new();
        BufReader::new(&s).read_line(&mut line).unwrap();
        let reply = r#"{"ok":false,"code":"x\u001b[2J","message":"m\u001b]0;pwn\u0007\nnext","problems":[{"path":"/p\u001b","code":"c","message":"\u001b[31mred"}]}"#;
        s.write_all(reply.as_bytes()).unwrap();
        s.write_all(b"\n").unwrap();
    });
    let o = b.owner(&["add-category", "saw", "S.A.W."], Some(&uid()));
    t.join().unwrap();
    assert_eq!(o.status.code(), Some(1));
    let out = text(&o);
    assert!(!out.contains('\u{1b}') && !out.contains('\u{7}'), "{out:?}");
    assert!(out.contains("m?]0;pwn?"), "{out:?}");
}

// ------------------------------------------------ portal-enrol-link (FT-253)

/// A box whose config has a Portal listener (on a port the service picks,
/// read back after `start`) and a sign-in host.
fn portal_box(name: &str) -> Box_ {
    let b = Box_::new(name);
    let path = b.root.join("config/flynnosd.toml");
    let mut cfg = fs::read_to_string(&path).unwrap();
    cfg.push_str("[portal]\nlisten = \"127.0.0.1:0\"\nhosts = [\"portal.example.test\"]\n");
    fs::write(&path, cfg).unwrap();
    b
}

/// One HTTP/1.1 request to the Portal listener, the whole answer as text.
fn http(port: u16, req: &str) -> String {
    use std::io::{Read, Write};
    // the service is ready (see `start`), so the listener is bound
    let mut s = std::net::TcpStream::connect(("127.0.0.1", port))
        .unwrap_or_else(|e| panic!("the Portal listener is not there: {e}"));
    s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    s.write_all(req.as_bytes()).unwrap();
    let mut out = String::new();
    let _ = s.read_to_string(&mut out);
    out
}

#[test]
fn portal_enrol_link_says_when_sign_in_is_off() {
    let mut b = Box_::new("plnk0");
    let u = uid();
    b.start(Some(&u));
    let o = b.owner(&["portal-enrol-link"], Some(&u));
    assert_eq!(o.status.code(), Some(1));
    assert!(text(&o).contains("portal_off"), "{}", text(&o));
}

#[test]
fn portal_enrol_link_prints_a_link_only_for_root_and_the_listener_signs_in() {
    let mut b = portal_box("plnk1");
    let u = uid();
    b.start(Some(&u));
    let port = b
        .portal_port
        .expect("the Portal listener's port in the log");

    // the first-passkey link, once on the terminal
    let o = b.owner(&["portal-enrol-link"], Some(&u));
    assert!(o.status.success(), "{}", text(&o));
    let out = text(&o);
    assert!(
        out.contains("https://portal.example.test/enrol#fos_el_"),
        "{out}"
    );
    assert!(out.contains("enrols the first passkey"), "{out}");
    // recovery says what it will do
    let o = b.owner(&["portal-enrol-link", "--recovery"], Some(&u));
    assert!(o.status.success(), "{}", text(&o));
    assert!(
        text(&o).contains("removes every other passkey"),
        "{}",
        text(&o)
    );
    let o = b.owner(
        &["portal-enrol-link", "--recovery", "--keep-other-passkeys"],
        Some(&u),
    );
    assert!(o.status.success(), "{}", text(&o));
    assert!(
        text(&o).contains("keeps the existing passkeys"),
        "{}",
        text(&o)
    );
    // a flag that does not make sense alone: a usage error, exit 2 like every
    // other parse error of the CLI (tests/cli.rs)
    let o = b.owner(&["portal-enrol-link", "--keep-other-passkeys"], Some(&u));
    assert_eq!(o.status.code(), Some(2));
    assert!(text(&o).contains("--recovery"), "{}", text(&o));

    // the listener is live: no cookie, no way in; the open routes answer
    let r = http(
        port,
        "GET /api/v1/auth/security HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
    );
    assert!(r.starts_with("HTTP/1.1 401"), "{r}");
    let r = http(
        port,
        &format!(
            "POST /api/v1/auth/signin/begin HTTP/1.1\r\nHost: localhost\r\nOrigin: http://localhost:{port}\r\nSec-Fetch-Site: same-origin\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}"
        ),
    );
    assert!(r.starts_with("HTTP/1.1 200"), "{r}");
    assert!(r.contains("\"rpId\":\"portal.example.test\""), "{r}");
    assert!(r.contains("\"userVerification\":\"required\""), "{r}");
    // an agent bearer token is no way in
    let r = http(
        port,
        "GET /api/v1/items HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer fos_at_AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA\r\nConnection: close\r\n\r\n",
    );
    assert!(r.starts_with("HTTP/1.1 401"), "{r}");
    // a cross-site POST is refused before anything else
    let r = http(
        port,
        "POST /api/v1/auth/signout HTTP/1.1\r\nHost: localhost\r\nSec-Fetch-Site: cross-site\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
    );
    assert!(r.starts_with("HTTP/1.1 403"), "{r}");
}

#[test]
fn portal_enrol_link_is_refused_to_a_peer_that_is_not_root() {
    if running_as_root() {
        return;
    }
    let mut b = portal_box("plnk2");
    b.start(None);
    let o = b.owner(&["portal-enrol-link"], Some(&uid()));
    assert_eq!(o.status.code(), Some(1));
    assert!(text(&o).contains("not_permitted"), "{}", text(&o));
}

/// FT-1519: a client that stopped waiting runs the same file again, on a new
/// connection. The ops must not be applied a second time.
#[test]
fn the_same_ops_file_is_applied_once() {
    let mut b = Box_::new("once");
    let u = uid();
    b.start(Some(&u));
    let ops = b.root.join("ops.json");
    // nothing in the rules refuses a second place of the same name
    let op =
        r#"[{"op":"create","kind":"place","fields":{"name":"made-up shed","type":"outdoor"}}]"#;
    fs::write(&ops, op).unwrap();
    let apply = || b.owner(&["apply", ops.to_str().unwrap()], Some(&u));
    let o = apply();
    assert!(o.status.success(), "{}", text(&o));
    let o = apply();
    assert_eq!(o.status.code(), Some(1), "{}", text(&o));
    assert!(text(&o).contains("already applied"), "{}", text(&o));
    // a changed file is another request
    fs::write(&ops, format!("{op}\n")).unwrap();
    let o = apply();
    assert!(o.status.success(), "{}", text(&o));
}

#[test]
fn a_rule_is_confirmed_only_at_the_version_the_owner_read() {
    let mut b = Box_::new("pin");
    b.start(Some(&uid()));
    let apply = |ops: &str| {
        let f = b.root.join("ops.json");
        fs::write(&f, ops).unwrap();
        b.owner(&["apply", f.to_str().unwrap()], Some(&uid()))
    };
    let o = apply(
        r#"[{"op":"create","kind":"rule","fields":{"code":"RULE-S-01","group":"S",
            "text":"first words","strength":"safety","scope":"all","decisions":["F-069.3"]}}]"#,
    );
    assert!(o.status.success(), "{}", text(&o));
    assert!(text(&o).contains("RL-1"), "{}", text(&o));

    // the id alone shows the text and confirms nothing
    let o = b.owner(&["confirm", "RL-1"], Some(&uid()));
    let out = text(&o);
    assert_eq!(o.status.code(), Some(1), "{out}");
    assert!(out.contains("first words"), "{out}");
    assert!(out.contains("owner confirm RL-1 v:1"), "{out}");
    assert!(!out.contains("changed since confirmed"), "{out}");
    // nor does an ops file that does not say which version
    let o = apply(r#"[{"op":"confirm","id":"RL-1"}]"#);
    assert_eq!(o.status.code(), Some(1), "{}", text(&o));
    assert!(text(&o).contains("expected_version"), "{}", text(&o));

    // the text changes after the owner read it: the old version is refused
    let o = apply(
        r#"[{"op":"update","id":"RL-1","expected_version":"v:1","set":{"text":"other words"}}]"#,
    );
    assert!(o.status.success(), "{}", text(&o));
    let o = b.owner(&["confirm", "RL-1", "v:1"], Some(&uid()));
    assert_eq!(o.status.code(), Some(1), "{}", text(&o));
    assert!(
        text(&o).contains("changed since it was read"),
        "{}",
        text(&o)
    );
    let o = b.owner(&["show", "RL-1"], Some(&uid()));
    assert!(text(&o).contains("RL-1 v:2 (proposed)"), "{}", text(&o));

    let o = b.owner(&["confirm", "RL-1", "v:2"], Some(&uid()));
    assert!(o.status.success(), "{}", text(&o));
    // an edit that sends it back to proposed reads as changed
    let o = apply(
        r#"[{"op":"update","id":"RL-1","expected_version":"v:3",
            "set":{"text":"third words","state":"proposed"}}]"#,
    );
    assert!(o.status.success(), "{}", text(&o));
    let o = b.owner(&["show", "RL-1"], Some(&uid()));
    assert!(text(&o).contains("changed since confirmed"), "{}", text(&o));
}

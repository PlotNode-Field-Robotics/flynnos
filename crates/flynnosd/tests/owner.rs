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
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        fs::write(
            root.join("config/flynnosd.toml"),
            format!("[log]\nformat = \"json\"\n[health]\nlisten = \"127.0.0.1:{port}\"\n"),
        )
        .unwrap();
        Box_ { root, daemon: None }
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
    fn start(&mut self, owner_uid: Option<&str>) {
        self.daemon = Some(
            self.cmd(&["run"], owner_uid)
                .stderr(Stdio::null())
                .spawn()
                .unwrap(),
        );
        let end = Instant::now() + Duration::from_secs(30);
        while Instant::now() < end {
            if self.sock().exists()
                && text(&self.cmd(&["status"], None).output().unwrap())
                    .contains("\"status\":\"ok\"")
            {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        panic!("the service did not come up");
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

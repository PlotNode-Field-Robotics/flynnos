//! End to end: the real binary, in a scratch directory, on synthetic data.

use disc_store_file::{FileStore, Recovery, SyncPolicy};
use flynnos_items::store::{CounterRng, ItemStore, ManualClock, Stamp};
use flynnos_items::{Actor, TestSchema};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

fn scratch(name: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("flynnosd-it-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&p);
    fs::create_dir_all(&p).unwrap();
    p
}

struct Box_ {
    root: PathBuf,
}

impl Box_ {
    fn new(name: &str) -> Box_ {
        Box_ {
            root: scratch(name),
        }
    }
    fn data(&self) -> PathBuf {
        self.root.join("data")
    }
    fn cmd(&self, args: &[&str]) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_flynnosd"));
        c.args(args)
            .env("HOME", &self.root)
            .env("FLYNNOS_DATA_DIR", self.data())
            .env("FLYNNOS_CONFIG_DIR", self.root.join("config"))
            .env("FLYNNOS_LOG_DIR", self.root.join("log"))
            .env_remove("FLYNNOS_CONFIG")
            .stdin(Stdio::null());
        c
    }
    fn run(&self, args: &[&str]) -> Output {
        self.cmd(args).output().unwrap()
    }
    fn write_config(&self, port: u16) {
        fs::create_dir_all(self.root.join("config")).unwrap();
        fs::write(
            self.root.join("config/flynnosd.toml"),
            format!("[log]\nformat = \"json\"\n[health]\nlisten = \"127.0.0.1:{port}\"\n"),
        )
        .unwrap();
    }
}

impl Drop for Box_ {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

fn text(o: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

/// `n` synthetic batches in the item ledger the daemon serves: each one
/// journal record plus its seal (the daemon starts the kernel, which reads the
/// ledger as items, so the data must be item records).
fn fill(data: &Path, n: u32) {
    fs::create_dir_all(data).unwrap();
    let store =
        FileStore::open(&data.join("disc.seg"), SyncPolicy::Always, Recovery::Refuse).unwrap();
    let (_reader, writer) = ItemStore::open_for_tests(
        store,
        Arc::new(TestSchema::default()),
        Arc::new(ManualClock::new(1)),
        Arc::new(CounterRng::default()),
    )
    .unwrap();
    let who = Actor {
        agent: "fill".into(),
        session: "s".into(),
    };
    for i in 1..=n {
        writer
            .journal_only(&who, &Stamp::AI_GUESS, serde_json::json!({"synthetic": i}))
            .unwrap();
    }
}

fn wait_for(mut f: impl FnMut() -> bool, what: &str) {
    let end = Instant::now() + Duration::from_secs(20);
    while Instant::now() < end {
        if f() {
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("timed out waiting for {what}");
}

fn wait_exit(child: &mut Child) -> std::process::ExitStatus {
    let end = Instant::now() + Duration::from_secs(20);
    while Instant::now() < end {
        if let Some(s) = child.try_wait().unwrap() {
            return s;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let _ = child.kill();
    panic!("daemon did not exit");
}

#[test]
fn version_help_and_usage_errors() {
    let b = Box_::new("misc");
    assert!(text(&b.run(&["version"])).starts_with("flynnosd 0."));
    assert!(text(&b.run(&["help"])).contains("usage: flynnosd"));
    let o = b.run(&["bogus"]);
    assert_eq!(o.status.code(), Some(2));
    assert!(text(&o).contains("unknown command"));
}

#[test]
fn paths_follow_the_environment() {
    let b = Box_::new("paths");
    let out = text(&b.run(&["paths"]));
    assert!(out.contains(&format!("data_dir={}", b.data().display())));
    assert!(out.contains("flynnosd.toml"));
    // A config file can set the data dir, a flag beats it.
    b.write_config(1);
    let mut cfg = fs::read_to_string(b.root.join("config/flynnosd.toml")).unwrap();
    cfg = format!("data_dir = \"/srv/from-config\"\n{cfg}");
    fs::write(b.root.join("config/flynnosd.toml"), cfg).unwrap();
    let mut c = b.cmd(&["paths"]);
    c.env_remove("FLYNNOS_DATA_DIR");
    assert!(text(&c.output().unwrap()).contains("data_dir=/srv/from-config"));
    let mut c = b.cmd(&["paths", "--data-dir", "/srv/from-flag"]);
    c.env_remove("FLYNNOS_DATA_DIR");
    assert!(text(&c.output().unwrap()).contains("data_dir=/srv/from-flag"));
}

#[test]
fn paths_and_status_show_the_home_zone() {
    let b = Box_::new("zone");
    // Default: Phoenix.
    assert!(text(&b.run(&["paths"])).contains("time_zone=America/Phoenix"));
    let st = text(&b.run(&["status"]));
    assert!(st.contains("time zone: America/Phoenix (now "), "{st}");
    assert!(st.contains("-07:00)"), "{st}");
    // Configured.
    fs::create_dir_all(b.root.join("config")).unwrap();
    fs::write(
        b.root.join("config/flynnosd.toml"),
        "time_zone = \"Asia/Kolkata\"\n",
    )
    .unwrap();
    assert!(text(&b.run(&["paths"])).contains("time_zone=Asia/Kolkata"));
    assert!(text(&b.run(&["status"])).contains("+05:30)"));
    // A bad zone is refused with the key named.
    fs::write(
        b.root.join("config/flynnosd.toml"),
        "time_zone = \"Mars/Olympus\"\n",
    )
    .unwrap();
    let o = b.run(&["paths"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(text(&o).contains("time_zone"), "{}", text(&o));
}

#[test]
fn a_bad_config_stops_run_with_a_clear_message() {
    let b = Box_::new("badcfg");
    fs::create_dir_all(b.root.join("config")).unwrap();
    fs::write(
        b.root.join("config/flynnosd.toml"),
        "[log]\nlevle = \"info\"\n",
    )
    .unwrap();
    let o = b.run(&["run"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(
        text(&o).contains("unknown config key `log.levle`"),
        "{}",
        text(&o)
    );
}

#[test]
fn daemon_runs_reports_health_locks_and_stops_cleanly_on_sigterm() {
    let b = Box_::new("daemon");
    let port = free_port();
    b.write_config(port);
    fill(&b.data(), 4);

    let mut d = b.cmd(&["run"]).stderr(Stdio::piped()).spawn().unwrap();
    wait_for(
        || {
            let o = b.run(&["status"]);
            o.status.success() && text(&o).contains("\"status\":\"ok\"")
        },
        "healthy status",
    );
    let status = text(&b.run(&["status"]));
    assert!(status.contains("\"records\":8"), "{status}");
    assert!(status.contains("\"head_seq\":7"), "{status}");

    // A second daemon on the same data dir is refused, and export says to stop first.
    let second = b.run(&["run"]);
    assert_eq!(second.status.code(), Some(1));
    assert!(
        text(&second).contains("in use by another flynnosd"),
        "{}",
        text(&second)
    );
    let out = b.root.join("held.flynnosx");
    let o = b.run(&["export", out.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(1));
    assert!(text(&o).contains("stop the service"), "{}", text(&o));

    let kill = Command::new("kill")
        .args(["-TERM", &d.id().to_string()])
        .status()
        .unwrap();
    assert!(kill.success());
    let st = wait_exit(&mut d);
    assert!(st.success(), "exit status {st:?}");
    let mut log = String::new();
    use std::io::Read;
    d.stderr.take().unwrap().read_to_string(&mut log).unwrap();
    for event in [
        "\"msg\":\"starting\"",
        "\"msg\":\"ready\"",
        "\"msg\":\"stopped\"",
    ] {
        assert!(log.contains(event), "missing {event} in:\n{log}");
    }
    // Lock released: not running, and a new daemon can start (checked via status exit code).
    assert_eq!(b.run(&["status"]).status.code(), Some(3));
}

#[test]
fn export_then_import_moves_the_data_and_the_new_daemon_serves_it() {
    let from = Box_::new("export-from");
    let to = Box_::new("import-to");
    fill(&from.data(), 5);
    let archive = from.root.join("move.flynnosx");

    let o = from.run(&["export", archive.to_str().unwrap()]);
    assert!(o.status.success(), "{}", text(&o));
    let out = text(&o);
    assert!(out.contains("store verified: 10 records"), "{out}");
    let digest = out
        .lines()
        .find_map(|l| l.strip_prefix("sha256 "))
        .unwrap()
        .to_string();

    // Never overwrites.
    assert!(
        !from
            .run(&["export", archive.to_str().unwrap()])
            .status
            .success()
    );
    // Refuses to write inside the data dir.
    let inside = from.data().join("x.flynnosx");
    assert!(
        text(&from.run(&["export", inside.to_str().unwrap()])).contains("outside the data dir")
    );

    // A wrong expected digest is refused before anything is written.
    let o = to.run(&[
        "import",
        archive.to_str().unwrap(),
        "--sha256",
        &"0".repeat(64),
    ]);
    assert!(!o.status.success());
    assert!(!to.data().exists() || fs::read_dir(to.data()).unwrap().count() == 0);

    let o = to.run(&["import", archive.to_str().unwrap(), "--sha256", &digest]);
    assert!(o.status.success(), "{}", text(&o));
    assert_eq!(
        fs::read(from.data().join("disc.seg")).unwrap(),
        fs::read(to.data().join("disc.seg")).unwrap()
    );
    // Not into a non-empty dir.
    let o = to.run(&["import", archive.to_str().unwrap()]);
    assert!(text(&o).contains("not empty"), "{}", text(&o));

    // The imported data is served by a daemon on the new side.
    let port = free_port();
    to.write_config(port);
    let mut d = to.cmd(&["run"]).stderr(Stdio::null()).spawn().unwrap();
    wait_for(
        || text(&to.run(&["status"])).contains("\"records\":10"),
        "imported data served",
    );
    Command::new("kill")
        .args(["-TERM", &d.id().to_string()])
        .status()
        .unwrap();
    assert!(wait_exit(&mut d).success());
}

#[test]
fn import_rejects_a_damaged_archive_and_leaves_the_data_dir_empty() {
    let from = Box_::new("dmg-from");
    let to = Box_::new("dmg-to");
    fill(&from.data(), 3);
    let archive = from.root.join("a.flynnosx");
    assert!(
        from.run(&["export", archive.to_str().unwrap()])
            .status
            .success()
    );
    let mut bytes = fs::read(&archive).unwrap();
    let mid = bytes.len() / 2;
    bytes[mid] ^= 0x55;
    fs::write(&archive, bytes).unwrap();
    let o = to.run(&["import", archive.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(1));
    assert!(text(&o).contains("archive is not valid"), "{}", text(&o));
    assert!(!to.data().exists() || fs::read_dir(to.data()).unwrap().count() == 0);
}

#[test]
fn export_refuses_a_store_whose_history_does_not_verify() {
    let b = Box_::new("badstore");
    fill(&b.data(), 3);
    let path = b.data().join("disc.seg");
    let mut bytes = fs::read(&path).unwrap();
    bytes[30] ^= 0xff;
    fs::write(&path, bytes).unwrap();
    let out = b.root.join("x.flynnosx");
    let o = b.run(&["export", out.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(1));
    assert!(!out.exists());
}

/// FT-1508, FT-1504: a history cut to a whole-record prefix replays cleanly,
/// so only the signed checkpoints show it; deleting those must not help.
#[test]
fn export_refuses_a_history_cut_short_or_stripped_of_its_checkpoints() {
    let b = Box_::new("cutstore");
    b.write_config(free_port());
    fill(&b.data(), 2);
    let store = b.data().join("disc.seg");
    let short = fs::read(&store).unwrap();
    fill(&b.data(), 3);
    assert!(b.run(&["sextant", "keygen"]).status.success());
    // the service signs a checkpoint of the whole history
    let mut d = b.cmd(&["run"]).stderr(Stdio::null()).spawn().unwrap();
    let ckpts = b.data().join("checkpoints");
    wait_for(|| ckpts.join("vkeys").exists(), "first checkpoint");
    Command::new("kill")
        .args(["-TERM", &d.id().to_string()])
        .status()
        .unwrap();
    assert!(wait_exit(&mut d).success());
    let full = fs::read(&store).unwrap();
    assert!(full.starts_with(&short) && full.len() > short.len());

    let export_with = |name: &str, flags: &[&str]| {
        let out = b.root.join(name);
        let mut args = vec!["export", out.to_str().unwrap()];
        args.extend(flags);
        let o = b.run(&args);
        (o.status.code(), text(&o), out.exists())
    };
    let export = |name: &str| export_with(name, &[]);
    let despite = |name: &str| export_with(name, &["--despite-checkpoint-failure"]);
    let (code, said, made) = export("good.flynnosx");
    assert!(code == Some(0) && made, "{said}");
    // with nothing wrong the flag changes nothing and warns of nothing
    let (code, said, made) = despite("good-flag.flynnosx");
    assert!(
        code == Some(0) && made && !said.contains("WARNING"),
        "{said}"
    );

    fs::write(&store, &short).unwrap();
    let (code, said, made) = export("cut.flynnosx");
    assert!(code == Some(1) && !made, "{said}");
    assert!(said.contains("history cut short?"), "{said}");
    // the refusal says what to do
    for hint in ["--despite-checkpoint-failure", "sextant keygen", "restore"] {
        assert!(said.contains(hint), "{hint} missing in: {said}");
    }
    // told to, it copies what is there, and says what is wrong with it
    let (code, said, made) = despite("cut-flag.flynnosx");
    assert!(code == Some(0) && made, "{said}");
    assert!(said.contains("history cut short?"), "{said}");
    assert!(said.contains("NOT vouched for"), "{said}");

    fs::remove_dir_all(&ckpts).unwrap();
    let (code, said, made) = export("stripped.flynnosx");
    assert!(code == Some(1) && !made, "{said}");
    assert!(said.contains("there is no checkpoint, but"), "{said}");
    assert_eq!(b.run(&["verify"]).status.code(), Some(1));
    let (code, said, made) = despite("stripped-flag.flynnosx");
    assert!(code == Some(0) && made, "{said}");
    assert!(said.contains("NOT vouched for"), "{said}");

    // the flag never gets a history through that does not replay: cut in the
    // middle of a record, altered, or gone with only checkpoints left
    fs::write(&store, &full[..full.len() - 3]).unwrap();
    let (code, said, made) = despite("torn.flynnosx");
    assert!(code == Some(1) && !made, "{said}");
    let mut altered = full.clone();
    altered[30] ^= 0xff;
    fs::write(&store, altered).unwrap();
    let (code, said, made) = despite("altered.flynnosx");
    assert!(code == Some(1) && !made, "{said}");
    fs::remove_file(&store).unwrap();
    fs::create_dir_all(&ckpts).unwrap();
    let (code, said, made) = despite("gone.flynnosx");
    assert!(code == Some(1) && !made, "{said}");
}

#[test]
fn an_unfinished_import_blocks_run_export_and_import() {
    let b = Box_::new("unfinished");
    fill(&b.data(), 2);
    // What a kill in the middle of an import leaves behind.
    fs::write(b.data().join("IMPORT-INCOMPLETE"), b"").unwrap();
    fs::create_dir_all(b.data().join(".import-staging")).unwrap();
    let before = fs::read(b.data().join("disc.seg")).unwrap();

    let o = b.run(&["run"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(text(&o).contains("unfinished import"), "{}", text(&o));
    let out = b.root.join("x.flynnosx");
    let o = b.run(&["export", out.to_str().unwrap()]);
    assert!(text(&o).contains("unfinished import"), "{}", text(&o));
    assert!(!out.exists());
    // Nothing was truncated or changed by any of that.
    assert_eq!(fs::read(b.data().join("disc.seg")).unwrap(), before);
}

#[test]
fn a_successful_import_leaves_no_marker_or_staging_and_the_lock_free() {
    let from = Box_::new("clean-from");
    let to = Box_::new("clean-to");
    fill(&from.data(), 2);
    let archive = from.root.join("a.flynnosx");
    assert!(
        from.run(&["export", archive.to_str().unwrap()])
            .status
            .success()
    );
    let o = to.run(&["import", archive.to_str().unwrap()]);
    assert!(o.status.success(), "{}", text(&o));
    assert!(text(&o).contains("IMPORTED INTO:"));
    assert!(!to.data().join("IMPORT-INCOMPLETE").exists());
    assert!(!to.data().join(".import-staging").exists());
}

/// One MCP client on the daemon's ledger socket, speaking exactly what a
/// `flynnos-mcp --data <data dir>/disc.seg` client sends.
struct SockClient {
    w: std::os::unix::net::UnixStream,
    r: std::io::BufReader<std::os::unix::net::UnixStream>,
    next: u64,
}

impl SockClient {
    fn connect(sock: &Path, agent: &str) -> SockClient {
        use std::io::{BufRead, Write};
        let w = std::os::unix::net::UnixStream::connect(sock).unwrap();
        let r = std::io::BufReader::new(w.try_clone().unwrap());
        let mut c = SockClient { w, r, next: 1 };
        writeln!(
            c.w,
            "{}",
            serde_json::json!({"flynnos_hub":1,"agent":agent,"session":"s1","time_zone":"America/Phoenix"})
        )
        .unwrap();
        let mut line = String::new();
        c.r.read_line(&mut line).unwrap();
        let v: serde_json::Value = serde_json::from_str(&line).unwrap();
        assert_eq!(v["ok"], true, "{line}");
        let init = c.request(
            "initialize",
            serde_json::json!({"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"t","version":"1"}}),
        );
        assert_eq!(init["result"]["serverInfo"]["name"], "flynnos-mcp");
        writeln!(
            c.w,
            "{}",
            serde_json::json!({"jsonrpc":"2.0","method":"notifications/initialized"})
        )
        .unwrap();
        c
    }

    fn request(&mut self, method: &str, params: serde_json::Value) -> serde_json::Value {
        use std::io::{BufRead, Write};
        let id = self.next;
        self.next += 1;
        writeln!(
            self.w,
            "{}",
            serde_json::json!({"jsonrpc":"2.0","id":id,"method":method,"params":params})
        )
        .unwrap();
        loop {
            let mut line = String::new();
            assert!(self.r.read_line(&mut line).unwrap() > 0, "socket closed");
            let v: serde_json::Value = serde_json::from_str(&line).unwrap();
            if v["id"] == serde_json::json!(id) {
                return v;
            }
        }
    }

    fn tool(&mut self, name: &str, args: serde_json::Value) -> serde_json::Value {
        let r = self.request(
            "tools/call",
            serde_json::json!({"name": name, "arguments": args}),
        );
        assert!(r.get("error").is_none(), "{r}");
        r["result"]["structuredContent"].clone()
    }
}

#[test]
fn the_daemon_serves_mcp_clients_on_the_ledger_socket() {
    use std::os::unix::fs::MetadataExt;
    let b = Box_::new("mcp");
    let port = free_port();
    b.write_config(port);
    let mut d = b.cmd(&["run"]).stderr(Stdio::null()).spawn().unwrap();
    let sock = b.data().join("disc.seg.mcp/sock");
    wait_for(|| sock.exists(), "the MCP socket");
    assert_eq!(
        fs::metadata(b.data().join("disc.seg.mcp")).unwrap().mode() & 0o777,
        0o700
    );
    // the socket exists from bind; its mode is set just after, inside the
    // folder only this user can enter
    wait_for(
        || fs::metadata(&sock).unwrap().mode() & 0o777 == 0o600,
        "the MCP socket at mode 0600",
    );
    // several clients at once, each with its own identity
    let handles: Vec<_> = (0..4)
        .map(|i| {
            let sock = sock.clone();
            std::thread::spawn(move || {
                let mut c = SockClient::connect(&sock, &format!("agent-{i}"));
                let p = c.tool(
                    "plan",
                    serde_json::json!({"ops":[{"op":"create","kind":"epic","fields":{"subject": format!("from {i}")}}]}),
                );
                let a = c.tool(
                    "apply",
                    serde_json::json!({"plan_id": p["plan_id"], "idempotency_key": format!("key-agent-{i}-0001")}),
                );
                assert!(a.get("error").is_none(), "{a}");
                c
            })
        })
        .collect();
    let mut clients: Vec<SockClient> = handles.into_iter().map(|h| h.join().unwrap()).collect();
    let r = clients[0].tool(
        "find",
        serde_json::json!({"queries":[{"count_only": true}]}),
    );
    assert_eq!(r["results"][0]["counts"]["total"], 4, "{r}");
    let h = clients[1]
        .tool("history", serde_json::json!({}))
        .to_string();
    for i in 0..4 {
        assert!(h.contains(&format!("agent-{i}")), "{h}");
    }
    // a bad hello is refused, and the connection is closed
    {
        use std::io::{BufRead, Write};
        let mut s = std::os::unix::net::UnixStream::connect(&sock).unwrap();
        writeln!(
            s,
            "{}",
            serde_json::json!({"flynnos_hub":1,"agent":"bad name","session":"s"})
        )
        .unwrap();
        let mut line = String::new();
        std::io::BufReader::new(s).read_line(&mut line).unwrap();
        assert!(line.contains("\"ok\":false"), "{line}");
    }
    drop(clients);
    let kill = Command::new("kill")
        .args(["-TERM", &d.id().to_string()])
        .status()
        .unwrap();
    assert!(kill.success());
    assert!(wait_exit(&mut d).success());
    assert!(!sock.exists(), "a clean stop removes the socket");
}

#[test]
fn the_daemon_runs_on_when_the_mcp_socket_cannot_be_made() {
    let b = Box_::new("longsock");
    let port = free_port();
    b.write_config(port);
    // a data dir whose socket path is longer than the OS allows
    let long = b.root.join("d".repeat(110));
    let mut d = b
        .cmd(&["run"])
        .env("FLYNNOS_DATA_DIR", &long)
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    wait_for(
        || {
            let o = b
                .cmd(&["status"])
                .env("FLYNNOS_DATA_DIR", &long)
                .output()
                .unwrap();
            o.status.success() && text(&o).contains("\"status\":\"ok\"")
        },
        "healthy status without the socket",
    );
    assert!(!long.join("disc.seg.mcp/sock").exists());
    let kill = Command::new("kill")
        .args(["-TERM", &d.id().to_string()])
        .status()
        .unwrap();
    assert!(kill.success());
    assert!(wait_exit(&mut d).success());
    let mut log = String::new();
    use std::io::Read;
    d.stderr.take().unwrap().read_to_string(&mut log).unwrap();
    assert!(log.contains("mcp socket off"), "{log}");
}

/// The value of the stored card seed, read straight from the secrets file.
fn stored_card_seed(b: &Box_) -> String {
    let p = b.data().join("secrets/values/sextant-card-key.secret.json");
    let v: serde_json::Value = serde_json::from_str(&fs::read_to_string(p).unwrap()).unwrap();
    v["value"].as_str().unwrap().to_string()
}

#[test]
fn sextant_keygen_prints_only_the_kid_and_public_key_and_the_card_is_signed() {
    let b = Box_::new("sextant");
    let port = free_port();
    b.write_config(port);
    fill(&b.data(), 2);

    // no key yet: the service runs and says the card is unsigned
    let mut d = b.cmd(&["run"]).stderr(Stdio::piped()).spawn().unwrap();
    wait_for(
        || text(&b.run(&["status"])).contains("\"card\":\"unsigned\""),
        "unsigned card in health",
    );
    wait_for(
        || b.data().join("sextant/card.json").exists(),
        "card.json written",
    );
    let card: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(b.data().join("sextant/card.json")).unwrap())
            .unwrap();
    assert!(card["sig"].is_null() && card["kid"].is_null(), "{card}");
    let kill = |d: &Child| {
        assert!(
            Command::new("kill")
                .args(["-TERM", &d.id().to_string()])
                .status()
                .unwrap()
                .success()
        )
    };
    kill(&d);
    assert!(wait_exit(&mut d).success());

    // keygen: stdout and stderr hold the kid and the public key, never the seed
    let o = b.run(&["sextant", "keygen"]);
    assert!(o.status.success(), "{}", text(&o));
    let seed = stored_card_seed(&b);
    let all = text(&o);
    assert!(
        all.contains("kid: k-") && all.contains("public key: "),
        "{all}"
    );
    assert!(!all.contains(&seed) && !all.contains(&seed[..20]), "{all}");
    // a second keygen is refused; the refusal holds no seed either
    let again = b.run(&["sextant", "keygen"]);
    assert_eq!(again.status.code(), Some(1));
    assert!(!text(&again).contains(&seed), "{}", text(&again));
    // rotating prints the new kid, lists the old one and still no seed
    let rot = b.run(&["sextant", "keygen", "--rotate"]);
    assert!(rot.status.success(), "{}", text(&rot));
    let seed2 = stored_card_seed(&b);
    assert_ne!(seed, seed2);
    let t = text(&rot);
    assert!(t.contains("prev: k-"), "{t}");
    assert!(!t.contains(&seed) && !t.contains(&seed2), "{t}");

    // restarted, the service signs, and its logs never hold the seed
    let mut d = b.cmd(&["run"]).stderr(Stdio::piped()).spawn().unwrap();
    wait_for(
        || text(&b.run(&["status"])).contains("\"card\":\"signed\""),
        "signed card in health",
    );
    kill(&d);
    assert!(wait_exit(&mut d).success());
    let mut log = String::new();
    use std::io::Read;
    d.stderr.take().unwrap().read_to_string(&mut log).unwrap();
    assert!(!log.contains(&seed2) && !log.contains(&seed), "{log}");
    assert!(log.contains("sextant open"), "{log}");
}

#[test]
fn check_config_accepts_a_good_file_and_names_the_path() {
    let b = Box_::new("chk-ok");
    b.write_config(1);
    let o = b.run(&["check-config"]);
    assert_eq!(o.status.code(), Some(0), "{}", text(&o));
    let want = format!("ok: {}", b.root.join("config/flynnosd.toml").display());
    assert!(text(&o).contains(&want), "{}", text(&o));
    // --config names another file
    let other = b.root.join("other.toml");
    fs::write(&other, "[sextant]\nprincipals = [\"desk-a\"]\n").unwrap();
    let o = b.run(&["check-config", "--config", other.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0), "{}", text(&o));
    assert!(text(&o).contains(&format!("ok: {}", other.display())));
}

#[test]
fn check_config_refuses_a_remote_name_in_principals_like_run() {
    let b = Box_::new("chk-principal");
    fs::create_dir_all(b.root.join("config")).unwrap();
    fs::write(
        b.root.join("config/flynnosd.toml"),
        "[sextant]\nprincipals = [\"desk-a\", \"remote-claude\"]\n",
    )
    .unwrap();
    let o = b.run(&["check-config"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(text(&o).contains("sextant.principals"), "{}", text(&o));
    // the same text `run` stops with
    let r = b.run(&["run"]);
    assert_eq!(r.status.code(), Some(1));
    assert!(text(&r).contains("sextant.principals"), "{}", text(&r));
}

#[test]
fn check_config_refuses_an_unknown_key() {
    let b = Box_::new("chk-key");
    fs::create_dir_all(b.root.join("config")).unwrap();
    fs::write(
        b.root.join("config/flynnosd.toml"),
        "[log]\nlevle = \"info\"\n",
    )
    .unwrap();
    let o = b.run(&["check-config"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(
        text(&o).contains("unknown config key `log.levle`"),
        "{}",
        text(&o)
    );
}

#[test]
fn check_config_checks_the_records_section() {
    let b = Box_::new("chk-records");
    fs::create_dir_all(b.root.join("config")).unwrap();
    let cfg = b.root.join("config/flynnosd.toml");
    // a good section
    fs::write(
        &cfg,
        "[records]\nquiet_min = 45\nhandoff_expire_h = 24\nimport_agents = [\"copy\"]\n[records.rule_scopes]\ndesk-a = [\"all\", \"pm\", \"PJ-2\"]\n",
    )
    .unwrap();
    let o = b.run(&["check-config"]);
    assert_eq!(o.status.code(), Some(0), "{}", text(&o));
    // an unknown key
    fs::write(&cfg, "[records]\nquiet_mins = 30\n").unwrap();
    let o = b.run(&["check-config"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(
        text(&o).contains("unknown config key `records.quiet_mins`"),
        "{}",
        text(&o)
    );
    // a value out of range
    fs::write(&cfg, "[records]\nquiet_min = 0\n").unwrap();
    let o = b.run(&["check-config"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(text(&o).contains("records.quiet_min"), "{}", text(&o));
}

/// F-103: a forget whose purge never ran (a crash) is finished by the start.
#[test]
fn run_deletes_what_is_left_of_a_forgotten_file() {
    let b = Box_::new("purge");
    b.write_config(free_port());
    let data = b.data();
    std::fs::create_dir_all(&data).unwrap();
    let hash = {
        let store =
            FileStore::open(&data.join("disc.seg"), SyncPolicy::Always, Recovery::Refuse).unwrap();
        let zone = flynnos_platform::HomeZone::default();
        let tron = std::sync::Arc::new(
            flynnos_tron::Tron::boot(
                store,
                flynnos_mcp::default_plugins(&zone).unwrap(),
                flynnos_tron::TronConfig::default(),
                std::sync::Arc::new(flynnos_items::store::SystemClock),
                std::sync::Arc::new(flynnos_items::store::OsRng),
            )
            .unwrap(),
        );
        let core = flynnos_mcp::Core::new(
            std::sync::Arc::clone(&tron),
            flynnos_mcp::Config {
                read_only: false,
                human: false,
                default_actor: None,
                time_zone: zone,
            },
        )
        .with_uploads(
            flynnos_mcp::blobs::Uploads::new(data.join("blobs"), &[], None, 1 << 30).unwrap(),
        );
        let agent = flynnos_tron::Principal::mcp("desk-a".to_owned(), "desk-a-s1".to_owned());
        let sent = core
            .upload_bytes(&agent, b"synthetic left over".to_vec(), "k-purge-up-1")
            .unwrap();
        let hash = sent.map(|(r, _)| r.hash).ok().unwrap();
        let me = flynnos_tron::Principal::web_owner("flynn", "portal:s1", "pk1");
        let report = tron
            .reader()
            .read(|v, _| flynnos_tron::interim::forget::report(v, &hash))
            .unwrap();
        let ops = serde_json::json!([{"op": "forget_file",
            "blob": format!("blob:sha256:{hash}"), "uses": report.uses()}]);
        let plan = tron.forget_plan(&me, &ops).unwrap();
        assert!(tron.forget_apply(&me, plan.n, "k-purge-forget").is_ok());
        hash
    };
    let id: flynnos_blobs::BlobId = format!("sha256:{hash}").parse().unwrap();
    let bytes = flynnos_blobs::BlobStore::path_in(&data.join("blobs"), &id);
    assert!(bytes.is_file());
    let mut d = b.cmd(&["run"]).stderr(Stdio::null()).spawn().unwrap();
    wait_for(|| !bytes.exists(), "the purge at start");
    d.kill().unwrap();
    d.wait().unwrap();
}

/// FT-1913: the arena cap is asked for in `main`, and says so when the
/// environment has already chosen. An unrelated glibc tunable chooses nothing.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
#[test]
fn regression_ft_1913_main_caps_the_arenas_unless_the_environment_chose() {
    let b = Box_::new("arenas");
    let said = |name: &str, value: &str| {
        let o = b
            .cmd(&["version"])
            .env_remove("MALLOC_ARENA_MAX")
            .env_remove("GLIBC_TUNABLES")
            .env(name, value)
            .output()
            .unwrap();
        assert!(o.status.success(), "{}", text(&o));
        text(&o).contains("arenas not capped")
    };
    assert!(said("MALLOC_ARENA_MAX", "4"));
    assert!(said("GLIBC_TUNABLES", "glibc.malloc.arena_max=4"));
    assert!(!said("GLIBC_TUNABLES", "glibc.malloc.tcache_count=7"));
}

/// The names of a process's threads.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn thread_names(pid: u32) -> Vec<String> {
    let Ok(tasks) = fs::read_dir(format!("/proc/{pid}/task")) else {
        return Vec::new();
    };
    tasks
        .flatten()
        .filter_map(|t| fs::read_to_string(t.path().join("comm")).ok())
        .map(|n| n.trim_end().to_string())
        .collect()
}

/// FT-1913: `flynnosd run` starts the trim thread.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
#[test]
fn regression_ft_1913_a_running_service_has_the_trim_thread() {
    let b = Box_::new("memtrim");
    b.write_config(free_port());
    let mut d = b.cmd(&["run"]).stderr(Stdio::null()).spawn().unwrap();
    let pid = d.id();
    wait_for(
        || thread_names(pid).iter().any(|n| n == "mem-trim"),
        "the mem-trim thread",
    );
    let _ = d.kill();
    let _ = d.wait();
}

/// FT-1913: `[memory] trim = false` starts no trim thread.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
#[test]
fn regression_ft_1913_trim_false_starts_no_trim_thread() {
    let b = Box_::new("memoff");
    b.write_config(free_port());
    let cfg = b.root.join("config/flynnosd.toml");
    let text_of = fs::read_to_string(&cfg).unwrap();
    fs::write(&cfg, format!("{text_of}[memory]\ntrim = false\n")).unwrap();
    fill(&b.data(), 1);
    let mut d = b.cmd(&["run"]).stderr(Stdio::null()).spawn().unwrap();
    let pid = d.id();
    // the thread would be started before the service, so long before it is healthy
    wait_for(
        || {
            let o = b.run(&["status"]);
            o.status.success() && text(&o).contains("\"status\":\"ok\"")
        },
        "healthy status",
    );
    let names = thread_names(pid);
    let _ = d.kill();
    let _ = d.wait();
    assert!(!names.is_empty(), "the service's threads were not read");
    assert!(!names.iter().any(|n| n == "mem-trim"), "{names:?}");
}

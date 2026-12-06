//! The Logs lens against the REAL service: `flynnosd run` on a temporary
//! data dir (its own log lines go through I/O TOWER) and the real
//! `flynnos-mcp` as the hub client, over stdio, like the forced command on
//! ARCADE. Build both first (`cargo build -p flynnosd -p flynnos-mcp`;
//! `cargo test --workspace` does).

use portal_live::client::McpClient;
use portal_live::config::CommandSpec;
use portal_live::logs::{self, Level, LogsView};
use serde_json::json;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

fn bin(name: &str) -> PathBuf {
    let exe = std::env::current_exe().expect("test exe");
    let p = exe
        .parent()
        .and_then(|d| d.parent())
        .expect("target dir")
        .join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
    assert!(
        p.exists(),
        "{} is missing: run `cargo build -p {name}`",
        p.display()
    );
    p
}

struct Daemon {
    child: Child,
    dir: PathBuf,
}

impl Daemon {
    fn start() -> Daemon {
        let dir = std::env::temp_dir().join(format!("portal-logs-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("cfg")).unwrap();
        // port 0: no clash with a service already on this machine
        std::fs::write(
            dir.join("cfg/flynnosd.toml"),
            "[health]\nlisten = \"127.0.0.1:0\"\n",
        )
        .unwrap();
        let child = Command::new(bin("flynnosd"))
            .args(["--config", &dir.join("cfg/flynnosd.toml").to_string_lossy()])
            .args(["--data-dir", &dir.join("data").to_string_lossy()])
            .args(["--log-dir", &dir.join("log").to_string_lossy()])
            .args(["--config-dir", &dir.join("cfg").to_string_lossy(), "run"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("flynnosd starts");
        Daemon { child, dir }
    }

    fn mcp(&self) -> CommandSpec {
        CommandSpec {
            program: bin("flynnos-mcp").to_string_lossy().into_owned(),
            args: vec![
                "--data".into(),
                self.dir
                    .join("data/disc.seg")
                    .to_string_lossy()
                    .into_owned(),
                "--agent".into(),
                "portal".into(),
                "--read-only".into(),
                "true".into(),
            ],
        }
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn read(c: &mut McpClient) -> LogsView {
    let find = c
        .call(
            "find",
            json!({"queries": [{"view": "logs", "limit": 150}], "max_bytes": 120_000}),
            Duration::from_secs(10),
        )
        .expect("find logs");
    let reg = c
        .call("get", json!({"ids": ["@logs"]}), Duration::from_secs(10))
        .expect("get @logs");
    LogsView::parse(&find, Some(&reg["items"][0]["fields"]), &[])
}

#[test]
fn the_lens_shows_the_services_own_lines_oldest_first_with_the_newest_last() {
    let d = Daemon::start();
    // wait for the daemon to say "ready" (and for the hub socket to exist)
    let end = Instant::now() + Duration::from_secs(30);
    let (mut c, mut v) = loop {
        assert!(Instant::now() < end, "the service never became ready");
        if let Ok(mut c) = McpClient::connect(&d.mcp(), Duration::from_secs(10)) {
            let v = read(&mut c);
            if v.entries.iter().any(|e| e.message == "ready") {
                break (c, v);
            }
        }
        std::thread::sleep(Duration::from_millis(200));
    };
    let msgs: Vec<&str> = v.entries.iter().map(|e| e.message.as_str()).collect();
    let at = |m: &str| {
        msgs.iter()
            .position(|x| *x == m)
            .unwrap_or_else(|| panic!("{m} in {msgs:?}"))
    };
    // startup order is the order on screen
    assert!(
        at("starting") < at("store open") && at("store open") < at("ready"),
        "{msgs:?}"
    );
    assert!(
        v.entries
            .windows(2)
            .all(|w| (w[0].at_ms, w[0].seq) <= (w[1].at_ms, w[1].seq)),
        "oldest first"
    );
    // the panel: tabs on top, the newest line last
    let (head, body) = logs::parts(&v, 0, Level::Info);
    assert!(head.len() == 2 && !body.is_empty());
    let last: String = body
        .last()
        .unwrap()
        .iter()
        .map(|s| s.text.as_str())
        .collect();
    // later services may still log after "ready" (usb scan): whatever is
    // newest is what the panel ends with
    let newest = &v.entries.last().unwrap().message;
    assert!(last.contains(newest.as_str()), "{last} / {newest}");
    // reading again later gives a view that is at least as new
    std::thread::sleep(Duration::from_millis(300));
    let again = read(&mut c);
    assert!(again.entries.len() >= v.entries.len());
    assert_eq!(
        again.entries.last().map(|e| e.seq),
        v.entries.last().map(|e| e.seq)
    );
    v.entries.clear();
}

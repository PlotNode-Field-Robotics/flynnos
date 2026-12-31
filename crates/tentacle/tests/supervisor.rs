//! The Home Assistant Supervisor collector (FT-821 H1), against a fake
//! Supervisor on a loopback port. Synthetic fixtures only
//! (tests/fixtures/supervisor). The token is a random canary that must
//! reach the fake Supervisor's `Authorization` header and nothing else.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use kora_core::{Event, Severity, Source};
use tentacle::collectors::Poll;
use tentacle::collectors::supervisor::{
    Endpoint, Http, MIN_POLL_DEADLINE, POLL_DEADLINE, SUPERVISOR_URL, Snapshot, Supervisor,
    Transport, iso_ms, parse_into,
};
use tentacle::config::Config;
use tentacle::out::{Jsonl, Line};
use tentacle::pipeline::{Out, Pipeline, Settings};
use tentacle::spool::{Kind, Spool};

/// Exactly the paths the brief allows (part 3, "What it reads").
const BRIEF_PATHS: [&str; 7] = [
    "/info",
    "/host/info",
    "/os/info",
    "/core/info",
    "/supervisor/info",
    "/resolution/info",
    "/backups/info",
];

/// 2099-01-02T03:00:00Z, one day after the newest fixture backup.
fn now() -> i64 {
    iso_ms("2099-01-02T03:00:00Z").unwrap()
}

fn fixture(name: &str) -> String {
    let p = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/supervisor")
        .join(name);
    std::fs::read_to_string(p).unwrap()
}

fn fixture_for(ep: Endpoint) -> String {
    fixture(match ep {
        Endpoint::Info => "info.json",
        Endpoint::HostInfo => "host-info.json",
        Endpoint::OsInfo => "os-info.json",
        Endpoint::CoreInfo => "core-info.json",
        Endpoint::SupervisorInfo => "supervisor-info.json",
        Endpoint::ResolutionInfo => "resolution-info.json",
        Endpoint::BackupsInfo => "backups-info.json",
    })
}

fn canary() -> String {
    let n = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    format!("canary{:x}{:x}tok", n, std::process::id())
}

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("tentacle-sup-test-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

// ---------- the fake Supervisor ----------

/// One request the fake saw: (method, path, Authorization header).
type Seen = Arc<Mutex<Vec<(String, String, Option<String>)>>>;

struct Fake {
    port: u16,
    seen: Seen,
    routes: Arc<Mutex<BTreeMap<String, (u16, String)>>>,
}

impl Fake {
    /// Serves every fixture with 200.
    fn start() -> Fake {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen: Seen = Arc::default();
        let routes: Arc<Mutex<BTreeMap<String, (u16, String)>>> = Arc::default();
        for ep in Endpoint::ALL {
            routes
                .lock()
                .unwrap()
                .insert(ep.path().to_string(), (200, fixture_for(ep)));
        }
        let (s, r) = (Arc::clone(&seen), Arc::clone(&routes));
        std::thread::spawn(move || {
            for conn in listener.incoming() {
                let Ok(conn) = conn else { continue };
                serve(conn, &s, &r);
            }
        });
        Fake { port, seen, routes }
    }

    fn set(&self, path: &str, status: u16, body: &str) {
        self.routes
            .lock()
            .unwrap()
            .insert(path.to_string(), (status, body.to_string()));
    }

    fn seen(&self) -> Vec<(String, String, Option<String>)> {
        self.seen.lock().unwrap().clone()
    }
}

fn serve(conn: TcpStream, seen: &Seen, routes: &Arc<Mutex<BTreeMap<String, (u16, String)>>>) {
    conn.set_read_timeout(Some(Duration::from_secs(5))).ok();
    let mut reader = BufReader::new(conn.try_clone().unwrap());
    let mut first = String::new();
    if reader.read_line(&mut first).is_err() || first.is_empty() {
        return;
    }
    let mut parts = first.split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let path = parts.next().unwrap_or("").to_string();
    let mut auth = None;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).is_err() || line == "\r\n" || line.is_empty() {
            break;
        }
        if let Some((k, v)) = line.split_once(':')
            && k.eq_ignore_ascii_case("authorization")
        {
            auth = Some(v.trim().to_string());
        }
    }
    seen.lock()
        .unwrap()
        .push((method.clone(), path.clone(), auth));
    let (status, body) = if method == "GET" {
        routes
            .lock()
            .unwrap()
            .get(&path)
            .cloned()
            .unwrap_or((404, "{\"result\":\"error\"}".into()))
    } else {
        (405, "{\"result\":\"error\"}".into())
    };
    let mut w = conn;
    let _ = write!(
        w,
        "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = w.flush();
}

fn supervisor(port: u16) -> Supervisor {
    Supervisor::new(
        Duration::from_secs(300),
        "TENTACLE_TEST_NEVER_SET_TOKEN".into(),
        7,
        Box::new(Http::loopback(port)),
    )
}

fn messages(ev: &[Event]) -> Vec<String> {
    ev.iter()
        .filter(|e| !e.fields.contains_key("sample"))
        .map(|e| e.message.clone())
        .collect()
}

fn assert_only_allowlisted(seen: &[(String, String, Option<String>)], token: &str) {
    assert!(!seen.is_empty());
    for (method, path, auth) in seen {
        assert_eq!(method, "GET", "only GET, never {method} {path}");
        assert!(
            BRIEF_PATHS.contains(&path.as_str()),
            "{path} is not on the allowlist"
        );
        assert_eq!(auth.as_deref(), Some(format!("Bearer {token}").as_str()));
    }
}

// ---------- the allowlist ----------

#[test]
fn the_allowlist_is_exactly_the_briefs_get_paths() {
    let paths: Vec<&str> = Endpoint::ALL.iter().map(|e| e.path()).collect();
    assert_eq!(paths, BRIEF_PATHS);
    for p in &paths {
        // The `default` role may read `info` endpoints and nothing else;
        // no service, log, stats or action path can be built.
        assert!(p.ends_with("/info"), "{p}");
        for bad in [
            "service", "logs", "stats", "restart", "update", "stop", "start",
        ] {
            assert!(!p.contains(bad), "{p}");
        }
    }
    assert_eq!(SUPERVISOR_URL, "http://supervisor");
}

#[test]
fn every_request_a_poll_makes_is_an_allowlisted_get_with_the_token() {
    let fake = Fake::start();
    let token = canary();
    let s = supervisor(fake.port);
    let (snap, errs) = s.read(&token);
    assert!(errs.is_empty(), "{errs:?}");
    assert!(snap.info.is_some() && snap.backups.is_some());
    let seen = fake.seen();
    assert_eq!(seen.len(), BRIEF_PATHS.len(), "one GET per endpoint");
    assert_only_allowlisted(&seen, &token);
}

// ---------- parsing and change events ----------

#[test]
fn fixtures_parse_and_private_fields_are_never_read() {
    let mut snap = Snapshot::default();
    for ep in Endpoint::ALL {
        parse_into(&mut snap, ep, &fixture_for(ep)).unwrap();
    }
    let dbg = format!("{snap:?}");
    assert!(!dbg.contains("example.test"), "host names are not kept");
    assert!(!dbg.contains("example-disk"), "disk ids are not kept");
    assert_eq!(snap.supervisor.as_ref().unwrap().addons.len(), 2);
    assert_eq!(snap.resolution.as_ref().unwrap().issues.len(), 2);
    assert!(
        parse_into(&mut snap, Endpoint::Info, "{\"result\":\"error\"}").is_err(),
        "a non-ok reply is an error"
    );
    assert!(parse_into(&mut snap, Endpoint::Info, "not json").is_err());
}

#[test]
fn each_change_becomes_exactly_one_event() {
    let fake = Fake::start();
    let token = canary();
    let mut s = supervisor(fake.port);
    let (snap, _) = s.read(&token);
    let mut out = Vec::new();
    s.assess(&snap, "DV-0", now(), &mut out);
    let m = messages(&out);
    let has = |t: &str| m.iter().filter(|x| x.as_str() == t).count();
    assert_eq!(has("os update available: 99.1 -> 99.2"), 1, "{m:?}");
    assert_eq!(has("supervisor update available: 2099.1.0 -> 2099.1.2"), 1);
    assert_eq!(has("app example_one update available: 1.0.0 -> 1.1.0"), 1);
    assert!(
        !m.iter().any(|x| x.starts_with("core update")),
        "core is current"
    );
    assert_eq!(has("app example_two is in the error state"), 1);
    assert_eq!(has("supervisor unhealthy: example_unhealthy"), 1);
    assert_eq!(has("supervisor unsupported: example_unsupported"), 1);
    assert_eq!(has("supervisor issue added: free_space (system)"), 1);
    assert_eq!(has("supervisor issue added: corrupt_repository (store)"), 1);
    assert!(
        !m.iter().any(|x| x.contains("backup")),
        "the newest backup is one day old: {m:?}"
    );
    assert_eq!(m.len(), 8, "{m:?}");
    for e in &out {
        assert_eq!(e.source, Source::App);
        assert_eq!(e.device, "DV-0");
    }
    let sample: Vec<_> = out
        .iter()
        .filter(|e| e.fields.get("sample").map(String::as_str) == Some("supervisor"))
        .collect();
    assert_eq!(sample.len(), 1);
    let f = &sample[0].fields;
    assert_eq!(f.get("disk_used_pct").map(String::as_str), Some("40.0"));
    assert_eq!(f.get("updates").map(String::as_str), Some("3"));
    assert_eq!(f.get("issues").map(String::as_str), Some("2"));
    assert_eq!(f.get("backup_age_h").map(String::as_str), Some("23"));
    assert_eq!(f.get("healthy").map(String::as_str), Some("true"));
    let open = |f: &BTreeMap<String, String>, k: &str| f.get(k).cloned();
    assert_eq!(
        open(f, "open_issues").as_deref(),
        Some("corrupt_repository free_space")
    );
    assert_eq!(
        open(f, "open_unhealthy").as_deref(),
        Some("example_unhealthy")
    );
    assert_eq!(
        open(f, "open_unsupported").as_deref(),
        Some("example_unsupported")
    );

    // The same state again: only the sample.
    let (snap2, _) = s.read(&token);
    let mut out2 = Vec::new();
    s.assess(&snap2, "DV-0", now() + 300_000, &mut out2);
    assert!(messages(&out2).is_empty(), "{:?}", messages(&out2));
    assert_eq!(out2.len(), 1);

    // One issue goes, the app recovers: one event each.
    fake.set(
        "/resolution/info",
        200,
        &fixture("resolution-info.json").replace(
            "{\"type\":\"free_space\",\"context\":\"system\",\"reference\":null,\"uuid\":\"i-0001\"},",
            "",
        ),
    );
    fake.set(
        "/supervisor/info",
        200,
        &fixture("supervisor-info.json").replace("\"state\":\"error\"", "\"state\":\"started\""),
    );
    let (snap3, _) = s.read(&token);
    let mut out3 = Vec::new();
    s.assess(&snap3, "DV-0", now() + 600_000, &mut out3);
    let m3 = messages(&out3);
    assert_eq!(
        m3,
        vec![
            "app example_two left the error state".to_string(),
            "supervisor issue cleared: free_space (system)".to_string(),
        ]
    );
    let f = &out3.last().unwrap().fields;
    assert_eq!(
        f.get("open_issues").map(String::as_str),
        Some("corrupt_repository")
    );
}

/// The update count and whether it is stale, from one poll.
fn update_count(s: &mut Supervisor, at: i64) -> (Option<String>, bool) {
    let (snap, _) = s.read(&canary());
    let mut out = Vec::new();
    s.assess(&snap, "DV-0", at, &mut out);
    let f = &out.last().expect("the sample").fields;
    (
        f.get("updates").cloned(),
        f.get("updates_stale").map(String::as_str) == Some("true"),
    )
}

/// A source that cannot be read keeps its last known updates, and a read that
/// failed is never a count of none (FT-2014).
#[test]
fn a_partial_or_failed_read_keeps_the_last_update_count_as_stale() {
    let fake = Fake::start();
    let mut s = supervisor(fake.port);
    let three = Some("3".to_string());
    // nothing known yet and nothing readable: no count at all
    for path in ["/os/info", "/core/info", "/supervisor/info"] {
        fake.set(path, 500, "");
    }
    assert_eq!(update_count(&mut s, now()), (None, true));
    for (path, file) in [
        ("/os/info", "os-info.json"),
        ("/core/info", "core-info.json"),
        ("/supervisor/info", "supervisor-info.json"),
    ] {
        fake.set(path, 200, &fixture(file));
    }
    assert_eq!(update_count(&mut s, now()), (three.clone(), false));
    // partial: the OS (one of the three updates) is not read
    fake.set("/os/info", 500, "");
    assert_eq!(update_count(&mut s, now()), (three.clone(), true));
    // failed: none of them is
    fake.set("/core/info", 500, "");
    fake.set("/supervisor/info", 500, "");
    assert_eq!(update_count(&mut s, now()), (three, true));
    // a real drop to none
    let none = |file: &str| {
        fixture(file).replace("\"update_available\":true", "\"update_available\":false")
    };
    fake.set("/os/info", 200, &none("os-info.json"));
    fake.set("/core/info", 200, &none("core-info.json"));
    fake.set("/supervisor/info", 200, &none("supervisor-info.json"));
    assert_eq!(update_count(&mut s, now()), (Some("0".to_string()), false));
}

#[test]
fn the_open_lists_leave_the_pipeline_as_they_are() {
    let fake = Fake::start();
    let mut s = supervisor(fake.port);
    fake.set(
        "/resolution/info",
        200,
        &fixture("resolution-info.json")
            .replace("free_space", "rpi_firmware_update_blocked")
            .replace("corrupt_repository", "detached_addon_missing"),
    );
    let (snap, _) = s.read(&canary());
    let mut events = Vec::new();
    s.assess(&snap, "DV-0", now(), &mut events);
    let mut p = Pipeline::new(Settings::new("DV-0"), 0).unwrap();
    let sample = events.pop().unwrap();
    let out = p.process(sample, now());
    let sent = out
        .iter()
        .find_map(|o| match o {
            Out::Event(e) if e.fields.contains_key("sample") => Some(e),
            _ => None,
        })
        .expect("the sample is sent");
    assert_eq!(
        sent.fields.get("open_issues").map(String::as_str),
        Some("detached_addon_missing rpi_firmware_update_blocked")
    );
}

#[test]
fn an_old_or_missing_backup_is_reported_once_a_day() {
    let fake = Fake::start();
    let token = canary();
    let mut s = supervisor(fake.port);
    let (snap, _) = s.read(&token);
    let later = iso_ms("2099-01-20T03:00:00Z").unwrap();
    let backups = |s: &mut Supervisor, at: i64, snap: &Snapshot| {
        let mut out = Vec::new();
        s.assess(snap, "DV-0", at, &mut out);
        messages(&out)
            .into_iter()
            .filter(|m| m.contains("backup"))
            .collect::<Vec<_>>()
    };
    assert_eq!(backups(&mut s, later, &snap), vec!["no backup in 18 days"]);
    assert!(backups(&mut s, later + 300_000, &snap).is_empty());
    assert_eq!(
        backups(&mut s, later + 24 * 3_600_000, &snap),
        vec!["no backup in 19 days"]
    );
    assert_eq!(
        backups(&mut s, now(), &snap),
        vec!["backup is recent again"]
    );

    let mut none = snap.clone();
    none.backups.as_mut().unwrap().backups.clear();
    assert_eq!(backups(&mut s, now(), &none), vec!["no backup found"]);
}

// ---------- failures ----------

#[test]
fn a_403_is_a_collector_state_and_never_carries_the_token() {
    let fake = Fake::start();
    let token = canary();
    // A reply that echoes the token must not leak it through an error.
    fake.set(
        "/backups/info",
        403,
        &format!("{{\"result\":\"error\",\"message\":\"bad token {token}\"}}"),
    );
    fake.set("/os/info", 500, &format!("oops {token}"));
    let mut s = supervisor(fake.port);
    let (snap, errs) = s.read(&token);
    assert_eq!(errs.len(), 2, "{errs:?}");
    assert!(errs[0].starts_with("/os/info: HTTP 500"), "{errs:?}");
    assert!(
        errs[1].starts_with("/backups/info: HTTP 403 (not allowed"),
        "{errs:?}"
    );
    for e in &errs {
        assert!(!e.contains(&token), "{e}");
    }
    assert!(snap.backups.is_none() && snap.os.is_none());
    assert!(snap.core.is_some(), "the other endpoints are still read");
    let mut out = Vec::new();
    s.assess(&snap, "DV-0", now(), &mut out);
    assert!(
        !messages(&out).iter().any(|m| m.contains("backup")),
        "an unreadable list is not 'no backup'"
    );
}

#[test]
fn no_supervisor_and_no_token_are_errors_not_crashes() {
    // Nothing listens on this port once the listener is dropped.
    let port = {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };
    let token = canary();
    let s = supervisor(port);
    let (snap, errs) = s.read(&token);
    assert_eq!(snap, Snapshot::default());
    assert_eq!(errs.len(), 7);
    assert!(errs.iter().all(|e| !e.contains(&token)));

    let mut s = supervisor(port);
    let mut out = Vec::new();
    let err = s.poll("DV-0", now(), &mut out).unwrap_err();
    assert_eq!(err, "TENTACLE_TEST_NEVER_SET_TOKEN is not set");
    assert!(out.is_empty());
}

// ---------- the token canary, end to end ----------

/// Run the events through the pipeline into an `--out` file, a warn log
/// and an on-disk spool, as the agent does; the canary is in none.
#[test]
fn the_token_never_reaches_the_pipeline_out_file_log_or_spool() {
    let fake = Fake::start();
    let token = canary();
    let mut s = supervisor(fake.port);
    let (snap, errs) = s.read(&token);
    assert!(errs.is_empty());
    let mut events = Vec::new();
    s.assess(&snap, "DV-0", now(), &mut events);

    let dir = tmp("canary");
    let mut out_file = Jsonl::open(&dir.join("out.jsonl"), 0).unwrap();
    let mut warn_log = Jsonl::open(&dir.join("log/would-have.jsonl"), 0).unwrap();
    let mut spool = Spool::open(&dir.join("spool"), 1024 * 1024).unwrap();
    let mut p = Pipeline::new(Settings::new("DV-0"), 0).unwrap();
    let mut n = 0;
    for e in events {
        for o in p.process(e, now()) {
            n += 1;
            match &o {
                Out::Event(e) => {
                    out_file.write(&Line::Event { event: e }).unwrap();
                    spool
                        .push(Kind::Event, e.severity, serde_json::to_value(e).unwrap())
                        .unwrap();
                }
                Out::WouldHave(w) => {
                    out_file.write(&Line::WouldHave { would_have: w }).unwrap();
                    warn_log.write(&Line::WouldHave { would_have: w }).unwrap();
                    spool
                        .push(
                            Kind::WouldHave,
                            Severity::Warning,
                            serde_json::to_value(w).unwrap(),
                        )
                        .unwrap();
                }
            }
        }
    }
    spool.sync().unwrap();
    assert!(n >= 10, "the events went through the pipeline");
    let mut all = String::new();
    for entry in walk(&dir) {
        all.push_str(&String::from_utf8_lossy(&std::fs::read(entry).unwrap()));
    }
    assert!(
        all.contains("supervisor issue added"),
        "the files were written"
    );
    assert!(!all.contains(&token), "the token canary leaked");
    assert!(!all.contains("example.test"), "a host name leaked");
    assert_only_allowlisted(&fake.seen(), &token);
    let _ = std::fs::remove_dir_all(&dir);
}

fn walk(d: &std::path::Path) -> Vec<PathBuf> {
    let mut v = Vec::new();
    for e in std::fs::read_dir(d).unwrap().flatten() {
        let p = e.path();
        if p.is_dir() {
            v.extend(walk(&p));
        } else {
            v.push(p);
        }
    }
    v
}

const CHILD_ENV: &str = "TENTACLE_TEST_SUPERVISOR_TOKEN";
const CHILD_PORT: &str = "TENTACLE_TEST_SUPERVISOR_PORT";

/// The child half of the next test: a real `poll` that reads the token
/// from its environment and prints what it produced.
#[test]
fn child_poll_from_the_environment() {
    let (Ok(port), Ok(_)) = (std::env::var(CHILD_PORT), std::env::var(CHILD_ENV)) else {
        return; // only meaningful when started by the parent test
    };
    let mut s = Supervisor::new(
        Duration::from_secs(300),
        CHILD_ENV.into(),
        7,
        Box::new(Http::loopback(port.parse().unwrap())),
    );
    let mut out = Vec::new();
    let res = s.poll("DV-0", now(), &mut out);
    eprintln!("poll result: {res:?}");
    for e in &out {
        println!("EVENT {}", serde_json::to_string(e).unwrap());
    }
    assert!(res.is_err(), "the fake refuses /host/info");
}

/// A real poll in a child process with the canary in its environment,
/// as the Supervisor hands it to an app: the token reaches the fake
/// Supervisor's header and nothing the process prints or reports.
#[test]
fn the_token_from_the_environment_reaches_only_the_header() {
    if std::env::var(CHILD_PORT).is_ok() {
        return;
    }
    let fake = Fake::start();
    fake.set("/host/info", 403, "{\"result\":\"error\"}");
    let token = canary();
    let exe = std::env::current_exe().unwrap();
    let o = std::process::Command::new(exe)
        .args(["--exact", "child_poll_from_the_environment", "--nocapture"])
        .env(CHILD_ENV, &token)
        .env(CHILD_PORT, fake.port.to_string())
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&o.stdout);
    let stderr = String::from_utf8_lossy(&o.stderr);
    assert!(o.status.success(), "{stdout}\n{stderr}");
    assert!(stdout.contains("EVENT "), "{stdout}");
    assert!(stderr.contains("/host/info: HTTP 403"), "{stderr}");
    assert!(!stdout.contains(&token) && !stderr.contains(&token));
    let seen = fake.seen();
    assert_eq!(seen.len(), 7);
    assert_only_allowlisted(&seen, &token);
}

// ---------- small pieces ----------

#[test]
fn iso_times_parse() {
    assert_eq!(iso_ms("1970-01-01T00:00:00Z"), Some(0));
    assert_eq!(iso_ms("1970-01-01T00:00:01.5+00:00"), Some(1500));
    assert_eq!(iso_ms("1970-01-01T01:00:00+01:00"), Some(0));
    assert_eq!(iso_ms("2000-03-01T00:00:00Z"), Some(951_868_800_000));
    assert_eq!(
        iso_ms("2099-01-01T03:00:00.123456+00:00"),
        Some(4_070_919_600_123)
    );
    assert!(iso_ms("2099-13-01T00:00:00Z").is_none());
    assert!(iso_ms("yesterday").is_none());
    assert!(iso_ms("2099-01-01T00:00:00+0100").is_none());
}

#[test]
fn iso_times_with_multibyte_characters_are_refused_not_a_panic() {
    // Six bytes after the seconds, but not six ASCII characters: the old
    // `&o[..1]` and `&o[3..4]` slices panicked on these.
    for bad in [
        "2099-01-01T00:00:00\u{e9}0:00",  // é (2 bytes) first
        "2099-01-01T00:00:00\u{20ac}:00", // € (3 bytes) first
        "2099-01-01T00:00:00+\u{e9}:00",  // é across the hours
        "2099-01-01T00:00:00+01\u{e9}0",  // é where the colon goes
        "2099-01-01T00:00:00\u{1f600}00", // a 4-byte emoji first
        "2099-01-01T00:00:00.\u{e9}",     // after the fraction dot
        "2099-01-01T00:00:00.12\u{e9}0:00",
        "\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}",
    ] {
        assert_eq!(iso_ms(bad), None, "{bad:?}");
    }
    // A multibyte character in every position of a good time.
    let good = "2099-01-01T03:00:00.123+01:00";
    for i in 0..=good.len() {
        for c in ['\u{e9}', '\u{20ac}', '\u{1f600}'] {
            let mut t = good.to_string();
            t.insert(i, c);
            let _ = iso_ms(&t);
            let mut t = good.to_string();
            if i < good.len() {
                t.replace_range(i..=i, &c.to_string());
                assert_eq!(iso_ms(&t), None, "{t:?}");
            }
        }
    }
}

// ---------- no redirects, no proxy ----------

/// A loopback server that gives every connection the same raw reply and
/// records each request's first line.
fn canned(reply: String) -> (u16, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let seen: Arc<Mutex<Vec<String>>> = Arc::default();
    let s = Arc::clone(&seen);
    std::thread::spawn(move || {
        for conn in listener.incoming() {
            let Ok(conn) = conn else { continue };
            conn.set_read_timeout(Some(Duration::from_secs(5))).ok();
            let mut reader = BufReader::new(conn.try_clone().unwrap());
            let mut first = String::new();
            let _ = reader.read_line(&mut first);
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).is_err() || line == "\r\n" || line.is_empty() {
                    break;
                }
            }
            s.lock().unwrap().push(first.trim().to_string());
            let mut w = conn;
            let _ = w.write_all(reply.as_bytes());
            let _ = w.flush();
        }
    });
    (port, seen)
}

fn ok_reply() -> String {
    let body = fixture("info.json");
    format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}

#[test]
fn a_redirect_is_never_followed() {
    // Where a redirect would send the token.
    let (elsewhere, elsewhere_seen) = canned(ok_reply());
    let (port, seen) = canned(format!(
        "HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:{elsewhere}/info\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
    ));
    let token = canary();
    let (status, _) = Http::loopback(port)
        .get(Endpoint::Info, &token, Duration::from_secs(5))
        .unwrap();
    assert_eq!(status, 302, "the redirect comes back as it is");
    let s = supervisor(port);
    let (snap, errs) = s.read(&token);
    assert!(snap.info.is_none());
    assert_eq!(errs.len(), 7);
    assert!(errs[0].starts_with("/info: HTTP 302"), "{errs:?}");
    assert_eq!(
        seen.lock().unwrap().len(),
        8,
        "every request reached the first host"
    );
    assert!(
        elsewhere_seen.lock().unwrap().is_empty(),
        "the redirect target was never asked"
    );
}

const PROXY_CHILD_PORT: &str = "TENTACLE_TEST_SUPERVISOR_PROXY_PORT";

/// The child half of the next test: one GET with proxy variables set in
/// its environment.
#[test]
fn child_get_with_proxy_variables() {
    let Ok(port) = std::env::var(PROXY_CHILD_PORT) else {
        return; // only meaningful when started by the parent test
    };
    let (status, _) = Http::loopback(port.parse().unwrap())
        .get(Endpoint::Info, "synthetic-token", Duration::from_secs(5))
        .unwrap();
    println!("STATUS {status}");
}

/// `HTTP_PROXY`, `HTTPS_PROXY` and `ALL_PROXY` (either case) are ignored:
/// the request goes straight to the Supervisor, and the proxy sees
/// nothing. Run in a child process so no test changes this process's
/// environment.
#[test]
fn proxy_variables_in_the_environment_are_ignored() {
    if std::env::var(PROXY_CHILD_PORT).is_ok() {
        return;
    }
    let fake = Fake::start();
    let (proxy, proxy_seen) = canned(ok_reply());
    let proxy_url = format!("http://127.0.0.1:{proxy}");
    let exe = std::env::current_exe().unwrap();
    let mut cmd = std::process::Command::new(exe);
    cmd.args(["--exact", "child_get_with_proxy_variables", "--nocapture"])
        .env(PROXY_CHILD_PORT, fake.port.to_string())
        .env_remove("NO_PROXY")
        .env_remove("no_proxy");
    for k in [
        "HTTP_PROXY",
        "http_proxy",
        "HTTPS_PROXY",
        "https_proxy",
        "ALL_PROXY",
        "all_proxy",
    ] {
        cmd.env(k, &proxy_url);
    }
    let o = cmd.output().unwrap();
    let stdout = String::from_utf8_lossy(&o.stdout);
    assert!(
        o.status.success(),
        "{stdout}\n{}",
        String::from_utf8_lossy(&o.stderr)
    );
    assert!(stdout.contains("STATUS 200"), "{stdout}");
    assert!(proxy_seen.lock().unwrap().is_empty(), "the proxy was used");
    let seen = fake.seen();
    assert_eq!(seen.len(), 1);
    assert_eq!(
        seen[0].1, "/info",
        "straight to the Supervisor, not via a proxy"
    );
}

// ---------- one deadline per poll ----------

#[test]
fn the_poll_deadline_is_the_interval_when_shorter() {
    let mk = |s| {
        Supervisor::new(
            Duration::from_secs(s),
            "TENTACLE_TEST_NEVER_SET_TOKEN".into(),
            7,
            Box::new(Http::loopback(1)),
        )
    };
    assert_eq!(mk(300).deadline(), POLL_DEADLINE);
    assert_eq!(mk(5).deadline(), Duration::from_secs(5));
    assert!(POLL_DEADLINE <= Duration::from_secs(60));
    // An interval of 0 still gets a real deadline, so a poll is not all
    // "skipped" (the config refuses 0 too; this covers any other caller).
    assert_eq!(mk(0).deadline(), MIN_POLL_DEADLINE);
    assert!(MIN_POLL_DEADLINE >= Duration::from_secs(1));
}

#[test]
fn a_zero_interval_still_gets_a_real_deadline() {
    let fake = Fake::start();
    let s = Supervisor::new(
        Duration::ZERO,
        "TENTACLE_TEST_NEVER_SET_TOKEN".into(),
        7,
        Box::new(Http::loopback(fake.port)),
    );
    let (snap, errs) = s.read(&canary());
    // Before the fix every endpoint was skipped; now the first read always
    // has the whole 1 s (later ones may still run out on a slow runner).
    assert!(snap.info.is_some(), "{errs:?}");
    assert!(!fake.seen().is_empty());
}

#[test]
fn a_zero_interval_is_refused_when_the_collector_is_on() {
    assert!(
        Config::parse(
            "device = \"DV-0\"\n[collectors.supervisor]\nenabled = true\ninterval_s = 0\n"
        )
        .is_err()
    );
    // Off, the setting is never used, so it is not checked.
    assert!(Config::parse("device = \"DV-0\"\n[collectors.supervisor]\ninterval_s = 0\n").is_ok());
    assert!(
        Config::parse(
            "device = \"DV-0\"\n[collectors.supervisor]\nenabled = true\ninterval_s = 1\n"
        )
        .is_ok()
    );
}

#[test]
fn a_hung_supervisor_cannot_make_a_poll_outlast_its_interval() {
    // Accepts every connection and never answers.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let held: Arc<Mutex<Vec<TcpStream>>> = Arc::default();
    let h = Arc::clone(&held);
    std::thread::spawn(move || {
        for conn in listener.incoming().flatten() {
            h.lock().unwrap().push(conn);
        }
    });
    let s = Supervisor::new(
        Duration::from_secs(1),
        "TENTACLE_TEST_NEVER_SET_TOKEN".into(),
        7,
        Box::new(Http::loopback(port)),
    );
    let start = Instant::now();
    let (snap, errs) = s.read(&canary());
    let took = start.elapsed();
    assert!(took < Duration::from_secs(3), "the poll took {took:?}");
    assert_eq!(snap, Snapshot::default());
    assert_eq!(errs.len(), 7, "{errs:?}");
    assert!(errs[0].starts_with("/info: timed out"), "{errs:?}");
    assert!(
        errs.iter()
            .any(|e| e.contains("skipped, poll deadline reached")),
        "{errs:?}"
    );
}

/// A Supervisor that answers the first read and then hangs: the read
/// before the deadline is kept, the hung one times out and the rest are
/// skipped. No race against the clock: the first read has the whole
/// deadline (5 s) to finish, and the hung read waits out exactly the time
/// left, so the outcome is the same on a slow or loaded runner.
#[test]
fn a_slow_supervisor_fills_what_it_can_before_the_deadline() {
    struct HangAfterFirst(Http);
    impl Transport for HangAfterFirst {
        fn get(
            &self,
            ep: Endpoint,
            token: &str,
            timeout: Duration,
        ) -> Result<(u16, String), String> {
            if ep == Endpoint::Info {
                return self.0.get(ep, token, timeout);
            }
            std::thread::sleep(timeout);
            Err("timed out".into())
        }
    }
    let fake = Fake::start();
    let s = Supervisor::new(
        Duration::from_secs(5),
        "TENTACLE_TEST_NEVER_SET_TOKEN".into(),
        7,
        Box::new(HangAfterFirst(Http::loopback(fake.port))),
    );
    let start = Instant::now();
    let (snap, errs) = s.read(&canary());
    let took = start.elapsed();
    assert!(took >= Duration::from_secs(4), "the poll took {took:?}");
    assert!(took < Duration::from_secs(30), "the poll took {took:?}");
    assert!(snap.info.is_some(), "the first read made it: {errs:?}");
    assert!(snap.backups.is_none(), "the last read did not");
    assert_eq!(errs.len(), 6, "{errs:?}");
    assert!(errs[0].starts_with("/host/info: timed out"), "{errs:?}");
    assert!(
        errs[1..]
            .iter()
            .all(|e| e.ends_with("skipped, poll deadline reached")),
        "{errs:?}"
    );
    assert_eq!(fake.seen().len(), 1, "only /info reached the Supervisor");
}

#[test]
fn the_config_switch_is_off_by_default_and_checked() {
    let c = Config::parse("device = \"DV-0\"").unwrap();
    assert!(!c.collectors.supervisor.enabled);
    assert_eq!(c.collectors.supervisor.token_env, "SUPERVISOR_TOKEN");
    let c = Config::parse(
        "device = \"DV-0\"\n[collectors.supervisor]\nenabled = true\ninterval_s = 300\nbackup_max_age_days = 3\n",
    )
    .unwrap();
    assert!(c.collectors.supervisor.enabled);
    assert_eq!(c.collectors.supervisor.backup_max_age_days, 3);
    for bad in ["", "lower", "HAS SPACE", "A=B", "1TOKEN", "9"] {
        assert!(
            Config::parse(&format!(
                "device = \"DV-0\"\n[collectors.supervisor]\nenabled = true\ntoken_env = \"{bad}\"\n"
            ))
            .is_err(),
            "{bad:?}"
        );
        // Checked only when the collector is on: a Tentacle that never
        // reads the Supervisor never fails on this setting.
        assert!(
            Config::parse(&format!(
                "device = \"DV-0\"\n[collectors.supervisor]\ntoken_env = \"{bad}\"\n"
            ))
            .is_ok(),
            "{bad:?}"
        );
    }
    for good in ["SUPERVISOR_TOKEN", "_T", "T1", "A_2_B"] {
        assert!(
            Config::parse(&format!(
                "device = \"DV-0\"\n[collectors.supervisor]\nenabled = true\ntoken_env = \"{good}\"\n"
            ))
            .is_ok(),
            "{good:?}"
        );
    }
    // No setting can move the token to another host.
    assert!(
        Config::parse("device = \"DV-0\"\n[collectors.supervisor]\nurl = \"http://x\"\n").is_err()
    );
}

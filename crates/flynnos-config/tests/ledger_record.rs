//! flynnos apply on ARCADE (FT-443, RL-47): the ledger record comes first,
//! the write is atomic and keeps a .prev, and `config migrate` round-trips
//! and keeps the old file. Synthetic data only.

use flynnos_config::apply::{self, Env, Opts, Targets};
use flynnos_config::migrate::{self, MigrateJob, Sources};
use flynnos_config::model::Config;
use flynnos_config::record::{Change, OwnerSocket, Recorder, checkpoint_ops};
use flynnos_config::store::Store;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

static N: AtomicU32 = AtomicU32::new(0);

/// A short temp dir name: a Unix socket path must fit in about 100 bytes.
struct Tmp(PathBuf);
impl Tmp {
    fn new() -> Tmp {
        let p = std::env::temp_dir().join(format!(
            "fc-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        ));
        std::fs::create_dir_all(&p).unwrap();
        Tmp(p)
    }
    fn path(&self, s: &str) -> PathBuf {
        self.0.join(s)
    }
}
impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

const OLD: &str = r#"
time_zone = "America/Phoenix"
data_dir = "/var/lib/flynnos-test"

[log]
level = "info"

[[device]]
id = "box"
plugin = "linux-host"
[device.ssh]
host = "box.example"
"#;

fn master(level: &str) -> String {
    format!(
        r#"
schema = 1

[home]
time_zone = "America/Phoenix"

[service]
data_dir = "/var/lib/flynnos-test"

[service.log]
level = "{level}"

[[device]]
id = "box"
plugin = "linux-host"
[device.ssh]
host = "box.example"

[machine.arcade]
runs = ["flynnosd"]
"#
    )
}

fn env(t: &Tmp) -> Env {
    Env {
        master: t.path("flynnos.toml"),
        state_dir: t.path("state"),
        targets: Targets {
            flynnosd: t.path("etc/flynnosd.toml"),
            portal: t.path("portal.toml"),
        },
        machine: "arcade".into(),
        author: "tester".into(),
    }
}

#[derive(Debug, Default)]
struct Fake {
    seen: Mutex<Vec<Change>>,
    fail: bool,
}
impl Recorder for Fake {
    fn record(&self, c: &Change) -> Result<String, String> {
        if self.fail {
            return Err("the service is down".into());
        }
        self.seen.lock().unwrap().push(c.clone());
        Ok("CP-1".into())
    }
}

fn opts(why: &str, rec: &Arc<Fake>) -> Opts {
    Opts {
        why: why.into(),
        approved: true,
        now: 10,
        recorder: Some(rec.clone()),
        ..Opts::default()
    }
}

fn live(t: &Tmp, e: &Env, level: &str) {
    std::fs::write(&e.master, master(level)).unwrap();
    std::fs::create_dir_all(t.path("etc")).unwrap();
}

#[test]
fn apply_refuses_an_invalid_config_and_leaves_the_old_one() {
    let t = Tmp::new();
    let e = env(&t);
    live(&t, &e, "info");
    std::fs::write(&e.targets.flynnosd, OLD).unwrap();
    // a level the real parser does not know
    std::fs::write(&e.master, master("shouting")).unwrap();
    let rec = Arc::new(Fake::default());
    let r = apply::apply(&e, &opts("bad level", &rec));
    assert!(r.is_err(), "an invalid config must be refused");
    assert_eq!(std::fs::read_to_string(&e.targets.flynnosd).unwrap(), OLD);
    assert!(
        rec.seen.lock().unwrap().is_empty(),
        "nothing recorded for a refused change"
    );
    assert_eq!(Store::new(&e.state_dir).current(), None);
    assert!(!t.path("etc/flynnosd.toml.prev").exists());
}

#[test]
fn the_write_is_atomic_and_keeps_a_prev_with_the_old_mode() {
    let t = Tmp::new();
    let e = env(&t);
    live(&t, &e, "debug");
    std::fs::write(&e.targets.flynnosd, OLD).unwrap();
    std::fs::set_permissions(&e.targets.flynnosd, std::fs::Permissions::from_mode(0o640)).unwrap();
    let rec = Arc::new(Fake::default());
    let out = apply::apply(&e, &opts("more logging", &rec)).unwrap();
    assert_eq!(out.generation, Some(1));
    let now = std::fs::read_to_string(&e.targets.flynnosd).unwrap();
    assert!(now.contains("debug"));
    let prev = t.path("etc/flynnosd.toml.prev");
    assert_eq!(std::fs::read_to_string(&prev).unwrap(), OLD);
    for p in [&e.targets.flynnosd, &prev] {
        let m = std::fs::metadata(p).unwrap().permissions().mode() & 0o7777;
        assert_eq!(m, 0o640, "{}", p.display());
    }
    assert!(out.saved.contains(&prev));
    // no temp files left in the config dir
    let mut left: Vec<String> = std::fs::read_dir(t.path("etc"))
        .unwrap()
        .flatten()
        .map(|x| x.file_name().to_string_lossy().into_owned())
        .collect();
    left.sort();
    assert_eq!(left, ["flynnosd.toml", "flynnosd.toml.prev"]);
}

#[test]
fn the_ledger_record_carries_who_and_why_and_no_values() {
    let t = Tmp::new();
    let e = env(&t);
    live(&t, &e, "debug");
    std::fs::write(&e.targets.flynnosd, OLD).unwrap();
    let rec = Arc::new(Fake::default());
    apply::apply(&e, &opts("raise log detail for a test", &rec)).unwrap();
    let seen = rec.seen.lock().unwrap();
    assert_eq!(seen.len(), 1, "one recorded change");
    let c = &seen[0];
    assert_eq!(c.author, "tester");
    assert_eq!(c.why, "raise log detail for a test");
    assert_eq!(c.machine, "arcade");
    assert_eq!(c.generation, Some(1));
    assert!(
        c.settings
            .iter()
            .any(|s| s.starts_with("flynnosd.log.level"))
    );
    let ops = checkpoint_ops(c).to_string();
    assert!(ops.contains("tester"), "{ops}");
    assert!(ops.contains("raise log detail for a test"), "{ops}");
    assert!(ops.contains("\"kind\":\"checkpoint\""), "{ops}");
    // setting names, never setting values
    assert!(!ops.contains("debug"), "{ops}");
    assert!(!ops.contains("box.example"), "{ops}");
}

#[test]
fn if_the_ledger_record_fails_nothing_is_written() {
    let t = Tmp::new();
    let e = env(&t);
    live(&t, &e, "debug");
    std::fs::write(&e.targets.flynnosd, OLD).unwrap();
    let rec = Arc::new(Fake {
        fail: true,
        ..Fake::default()
    });
    let r = apply::apply(&e, &opts("x", &rec)).unwrap_err().to_string();
    assert!(r.contains("nothing was written"), "{r}");
    assert_eq!(std::fs::read_to_string(&e.targets.flynnosd).unwrap(), OLD);
    assert!(!t.path("etc/flynnosd.toml.prev").exists());
    let s = Store::new(&e.state_dir);
    assert_eq!(s.current(), None, "no generation either");
}

#[test]
fn a_recorded_change_needs_a_reason() {
    let t = Tmp::new();
    let e = env(&t);
    live(&t, &e, "debug");
    std::fs::write(&e.targets.flynnosd, OLD).unwrap();
    let rec = Arc::new(Fake::default());
    let r = apply::apply(&e, &opts("  ", &rec)).unwrap_err().to_string();
    assert!(r.contains("--why"), "{r}");
    assert_eq!(std::fs::read_to_string(&e.targets.flynnosd).unwrap(), OLD);
    assert!(rec.seen.lock().unwrap().is_empty());
}

#[test]
fn a_secret_looking_value_never_reaches_a_preview_or_a_record() {
    let t = Tmp::new();
    let e = env(&t);
    live(&t, &e, "info");
    let bad = master("info").replace(
        "[service.log]",
        "[service.ssh]\napi_token = \"ghp_abcdefghijklmnopqrstuvwxyz0123456789\"\n[service.log]",
    );
    std::fs::write(&e.master, bad).unwrap();
    let rec = Arc::new(Fake::default());
    // refused at the preview: the text is never echoed
    let p = apply::preview(&e).unwrap_err().to_string();
    assert!(p.contains("secret"), "{p}");
    assert!(!p.contains("ghp_abcdef"), "{p}");
    let r = apply::apply(&e, &opts("x", &rec)).unwrap_err().to_string();
    assert!(!r.contains("ghp_abcdef"), "{r}");
    assert!(rec.seen.lock().unwrap().is_empty());
    // a named credential is fine and the name is all that shows
    let named = master("info").replace(
        "plugin = \"linux-host\"",
        "plugin = \"linux-host\"\n[device.native]\nurl = \"http://box.example:8123\"\ncredential = \"box.admin-token\"",
    );
    std::fs::write(&e.master, named).unwrap();
    let plan = apply::preview(&e).unwrap();
    assert!(plan.render().contains("credential"));
}

#[test]
fn a_long_change_still_fits_the_checkpoint_limits() {
    let c = Change {
        kind: "apply".into(),
        machine: "arcade".into(),
        author: "a".repeat(100),
        why: "w".repeat(1000),
        generation: Some(3),
        plan_hash: "0123456789abcdef".into(),
        files: vec![],
        settings: (0..60)
            .map(|i| format!("flynnosd.key{i} (RESTART)"))
            .collect(),
        failed: None,
    };
    let ops = checkpoint_ops(&c);
    let f = &ops[0]["fields"];
    assert!(f["summary"].as_str().unwrap().chars().count() <= 300);
    let done = f["done"].as_array().unwrap();
    assert!(done.len() <= 20);
    assert!(
        done.iter()
            .all(|d| d.as_str().unwrap().chars().count() <= 200)
    );
    assert!(
        done.last()
            .unwrap()
            .as_str()
            .unwrap()
            .contains("more settings")
    );
}

#[test]
fn the_owner_socket_client_sends_the_checkpoint_and_reads_the_answer() {
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixListener;
    let t = Tmp::new();
    let data = t.path("d");
    let sock = flynnosd::owner::socket_path(&data);
    std::fs::create_dir_all(sock.parent().unwrap()).unwrap();
    let l = UnixListener::bind(&sock).unwrap();
    let srv = std::thread::spawn(move || {
        let (s, _) = l.accept().unwrap();
        let mut line = String::new();
        BufReader::new(&s).read_line(&mut line).unwrap();
        let mut w = &s;
        writeln!(w, "{{\"ok\":true,\"created\":[\"CP-42\"]}}").unwrap();
        line
    });
    let c = Change {
        kind: "apply".into(),
        machine: "arcade".into(),
        author: "tester".into(),
        why: "because".into(),
        generation: Some(1),
        plan_hash: "abc".into(),
        files: vec![],
        settings: vec![],
        failed: None,
    };
    let id = OwnerSocket { data: data.clone() }.record(&c).unwrap();
    assert_eq!(id, "CP-42");
    let sent = srv.join().unwrap();
    let v: serde_json::Value = serde_json::from_str(sent.trim()).unwrap();
    assert_eq!(v["ops"][0]["kind"], "checkpoint");
    assert!(
        v["ops"][0]["fields"]["summary"]
            .as_str()
            .unwrap()
            .contains("because")
    );
    // nobody listening: an error, which stops the apply
    let none = OwnerSocket {
        data: t.path("nothing"),
    }
    .record(&c)
    .unwrap_err();
    assert!(none.contains("cannot reach"), "{none}");
}

#[test]
fn restart_only_names_flynnosd_and_only_if_its_file_was_written() {
    let t = Tmp::new();
    let e = env(&t);
    assert_eq!(
        apply::units_to_restart(std::slice::from_ref(&e.targets.flynnosd), &e.targets),
        ["flynnosd.service"]
    );
    assert!(
        apply::units_to_restart(std::slice::from_ref(&e.targets.portal), &e.targets).is_empty()
    );
    assert!(apply::units_to_restart(&[], &e.targets).is_empty());
}

// ---- config migrate ----

fn job<'a>(
    flynnosd: &'a Path,
    master: &'a Path,
    rec: Option<&'a dyn Recorder>,
    why: &'a str,
) -> MigrateJob<'a> {
    MigrateJob {
        flynnosd,
        master,
        machine: "arcade",
        author: "tester",
        why,
        recorder: rec,
    }
}

#[test]
fn migrate_round_trips_and_keeps_the_old_file() {
    let t = Tmp::new();
    let flynnosd = t.path("flynnosd.toml");
    let master_path = t.path("flynnos.toml");
    std::fs::write(&flynnosd, OLD).unwrap();
    std::fs::set_permissions(&flynnosd, std::fs::Permissions::from_mode(0o640)).unwrap();
    let rec = Fake::default();
    let text = migrate::install(&job(
        &flynnosd,
        &master_path,
        Some(&rec),
        "move to flynnos.toml",
    ))
    .unwrap();
    // the old file is untouched and a copy is kept
    assert_eq!(std::fs::read_to_string(&flynnosd).unwrap(), OLD);
    let keep = migrate::pre_migrate_path(&flynnosd);
    assert_eq!(std::fs::read_to_string(&keep).unwrap(), OLD);
    assert_eq!(
        std::fs::metadata(&master_path)
            .unwrap()
            .permissions()
            .mode()
            & 0o7777,
        0o640
    );
    // the new file generates the same flynnosd.toml, and only that file
    let c = Config::parse(&text).unwrap();
    c.check().unwrap();
    let r = c.resolve("arcade").unwrap();
    assert_eq!(r.components.len(), 1);
    let old: toml::Table = OLD.parse().unwrap();
    assert_eq!(r.components[0].table, old);
    migrate::verify_round_trip(OLD, &text, "arcade").unwrap();
    // one record, with who and why
    let seen = rec.seen.lock().unwrap();
    assert_eq!(seen.len(), 1);
    assert_eq!(
        (seen[0].author.as_str(), seen[0].why.as_str()),
        ("tester", "move to flynnos.toml")
    );
    drop(seen);
    // and the first apply over it changes nothing
    let e = Env {
        master: master_path.clone(),
        state_dir: t.path("state"),
        targets: Targets {
            flynnosd: flynnosd.clone(),
            portal: t.path("portal.toml"),
        },
        machine: "arcade".into(),
        author: "tester".into(),
    };
    assert!(apply::preview(&e).unwrap().lines.is_empty());
    // a second migrate is refused
    assert!(
        migrate::install(&job(&flynnosd, &master_path, None, ""))
            .unwrap_err()
            .contains("already exists")
    );
}

#[test]
fn migrate_undo_puts_everything_back() {
    let t = Tmp::new();
    let flynnosd = t.path("flynnosd.toml");
    let master_path = t.path("flynnos.toml");
    std::fs::write(&flynnosd, OLD).unwrap();
    migrate::install(&job(&flynnosd, &master_path, None, "")).unwrap();
    // apply a change so the live file is no longer the old bytes
    let e = Env {
        master: master_path.clone(),
        state_dir: t.path("state"),
        targets: Targets {
            flynnosd: flynnosd.clone(),
            portal: t.path("portal.toml"),
        },
        machine: "arcade".into(),
        author: "tester".into(),
    };
    let edited = std::fs::read_to_string(&master_path)
        .unwrap()
        .replace("info", "debug");
    std::fs::write(&master_path, edited).unwrap();
    apply::apply(
        &e,
        &Opts {
            approved: true,
            now: 5,
            ..Opts::default()
        },
    )
    .unwrap();
    assert!(
        std::fs::read_to_string(&flynnosd)
            .unwrap()
            .contains("debug")
    );
    migrate::undo(&job(&flynnosd, &master_path, None, "")).unwrap();
    assert_eq!(std::fs::read_to_string(&flynnosd).unwrap(), OLD);
    assert!(!master_path.exists());
    assert!(migrate::undone_path(&master_path).exists());
    // nothing was deleted: the generated version is kept as .prev
    let prev = std::fs::read_to_string(t.path("flynnosd.toml.prev")).unwrap();
    assert!(prev.contains("debug"));
}

#[test]
fn migrate_with_a_failing_ledger_writes_nothing() {
    let t = Tmp::new();
    let flynnosd = t.path("flynnosd.toml");
    let master_path = t.path("flynnos.toml");
    std::fs::write(&flynnosd, OLD).unwrap();
    let rec = Fake {
        fail: true,
        ..Fake::default()
    };
    let r = migrate::install(&job(&flynnosd, &master_path, Some(&rec), "x")).unwrap_err();
    assert!(r.contains("nothing was written"), "{r}");
    assert!(!master_path.exists());
    assert!(!migrate::pre_migrate_path(&flynnosd).exists());
    // a recorded migrate also needs a reason
    let rec = Fake::default();
    let r = migrate::install(&job(&flynnosd, &master_path, Some(&rec), "")).unwrap_err();
    assert!(r.contains("--why"), "{r}");
    assert!(!master_path.exists());
}

#[test]
fn migrate_for_a_machine_names_only_flynnosd() {
    let text = migrate::migrate_for(
        &Sources {
            flynnosd: Some(OLD.into()),
            portal: None,
        },
        Some("arcade"),
    )
    .unwrap();
    assert!(text.contains("[machine.arcade]"), "{text}");
    let c = Config::parse(&text).unwrap();
    assert_eq!(c.machines(), ["arcade"]);
}

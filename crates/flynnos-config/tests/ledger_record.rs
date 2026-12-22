//! flynnos apply on ARCADE (FT-443, RL-47): the ledger record comes first,
//! the write is atomic and keeps a .prev, and `config migrate` round-trips
//! and keeps the old file. Synthetic data only.

use flynnos_config::apply::{self, Env, Opts, Targets};
use flynnos_config::migrate::{self, MigrateJob, Sources};
use flynnos_config::model::Config;
use flynnos_config::record::{
    Change, OwnerSocket, Recorder, check_unrecorded_allowed, checkpoint_ops, recording_required,
    resolve_author, unrecorded_why,
};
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
        restart: |_| Ok(()),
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
        rollback_of: None,
        master_rewritten: false,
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
        rollback_of: None,
        master_rewritten: false,
        failed: None,
    };
    let id = OwnerSocket {
        data: data.clone(),
        owner_uid: flynnos_mcp::hub::euid(),
    }
    .record(&c)
    .unwrap();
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
    let none = OwnerSocket::new(t.path("nothing")).record(&c).unwrap_err();
    assert!(none.contains("cannot look at"), "{none}");
}

#[test]
fn a_linked_missing_or_user_controlled_data_dir_trusts_no_one() {
    use flynnos_config::record::trusted_owner;
    let t = Tmp::new();
    let real = t.path("real");
    std::fs::create_dir_all(&real).unwrap();
    let link = t.path("link");
    std::os::unix::fs::symlink(&real, &link).unwrap();
    // a temp dir sits under folders root does not control alone (/tmp is
    // world-writable; $TMPDIR is the user's), so new() trusts no one there:
    // `sudo flynnos apply --ledger-data ~/fake` cannot fake the record
    assert_eq!(OwnerSocket::new(real.clone()).owner_uid, u32::MAX);
    assert_eq!(OwnerSocket::new(link.clone()).owner_uid, u32::MAX);
    assert_eq!(OwnerSocket::new(t.path("missing")).owner_uid, u32::MAX);
    assert_eq!(OwnerSocket::new("relative/dir".into()).owner_uid, u32::MAX);
    // a missing dir or a link is refused whoever "root" is
    let me = flynnos_mcp::hub::euid();
    let top = t.path("");
    assert_eq!(trusted_owner(&link, me, &top, &[me]), None);
    assert_eq!(trusted_owner(&t.path("missing"), me, &top, &[me]), None);
}

#[test]
fn passwd_uid_finds_only_the_named_user() {
    use flynnos_config::record::passwd_uid;
    let p = "root:x:0:0:root:/root:/bin/bash\nflynnos:x:991:991::/var/lib/flynnos:/usr/sbin/nologin\nflynnosx:x:5:5::/:/bin/sh\n";
    assert_eq!(passwd_uid(p, "flynnos"), Some(991));
    assert_eq!(passwd_uid(p, "root"), Some(0));
    assert_eq!(passwd_uid(p, "flynno"), None);
    assert_eq!(passwd_uid(p, "nobody"), None);
    assert_eq!(
        passwd_uid("flynnos:x:notanumber:1::/:/bin/sh", "flynnos"),
        None
    );
}

/// The ancestor rule, on a tree this test owns end to end (it plays root).
#[test]
fn the_data_dirs_owner_is_trusted_only_under_root_controlled_folders() {
    use flynnos_config::record::trusted_owner;
    use std::os::unix::fs::PermissionsExt;
    let t = Tmp::new();
    let me = flynnos_mcp::hub::euid();
    let top = t.path("top");
    let lib = top.join("lib");
    let data = lib.join("flynnos");
    std::fs::create_dir_all(&data).unwrap();
    let mode = |d: &std::path::Path, m: u32| {
        std::fs::set_permissions(d, std::fs::Permissions::from_mode(m)).unwrap()
    };
    mode(&top, 0o755);
    mode(&lib, 0o755);
    mode(&data, 0o700);
    // root-controlled chain: the data dir's owner is trusted
    assert_eq!(trusted_owner(&data, me, &top, &[me]), Some(me));
    // a data dir owned by someone who is neither root nor the service user
    // (like /home/u under root's /home): no one
    assert_eq!(trusted_owner(&data, me, &top, &[me.wrapping_add(7)]), None);
    // a group-writable folder in the chain: no one
    mode(&lib, 0o775);
    assert_eq!(trusted_owner(&data, me, &top, &[me]), None);
    // world-writable top (like /tmp): no one
    mode(&lib, 0o755);
    mode(&top, 0o777);
    assert_eq!(trusted_owner(&data, me, &top, &[me]), None);
    mode(&top, 0o755);
    // a chain owned by someone other than "root": no one
    assert_eq!(trusted_owner(&data, me.wrapping_add(1), &top, &[me]), None);
    // outside the top, or the top itself: no one
    assert_eq!(trusted_owner(&top, me, &top, &[me]), None);
    assert_eq!(trusted_owner(&t.path("elsewhere"), me, &top, &[me]), None);
    // a link in the chain: no one
    let other = t.path("other");
    std::fs::create_dir_all(other.join("flynnos")).unwrap();
    std::os::unix::fs::symlink(&other, top.join("via")).unwrap();
    assert_eq!(
        trusted_owner(&top.join("via").join("flynnos"), me, &top, &[me]),
        None
    );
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
        0o600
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
        restart: |_| Ok(()),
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
        restart: |_| Ok(()),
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

// ---- review round: author, socket trust, follow-ups, recorder choice ----

fn change() -> Change {
    Change {
        kind: "apply".into(),
        machine: "arcade".into(),
        author: "tester".into(),
        why: "because".into(),
        generation: Some(1),
        plan_hash: "abc".into(),
        files: vec![],
        settings: vec![],
        rollback_of: None,
        master_rewritten: false,
        failed: None,
    }
}

/// A fake owner socket that answers once with `reply`.
fn serve(t: &Tmp, reply: &'static str) -> (PathBuf, std::thread::JoinHandle<()>) {
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixListener;
    let data = t.path("d");
    let sock = flynnosd::owner::socket_path(&data);
    std::fs::create_dir_all(sock.parent().unwrap()).unwrap();
    let l = UnixListener::bind(&sock).unwrap();
    let h = std::thread::spawn(move || {
        if let Ok((s, _)) = l.accept() {
            let mut line = String::new();
            let _ = BufReader::new(&s).read_line(&mut line);
            let mut w = &s;
            let _ = writeln!(w, "{reply}");
        }
    });
    (data, h)
}

#[test]
fn authors_come_from_the_login_uid_not_the_environment() {
    let passwd = "root:x:0:0::/root:/bin/sh\nalice:x:1000:1000::/home/alice:/bin/sh\nflynn:x:1001:1001::/h:/bin/sh\n";
    // root: FLYNNOS_AUTHOR and USER are ignored
    let a = resolve_author(
        true,
        Some(1000),
        passwd,
        None,
        None,
        Some("flynn"),
        Some("flynn"),
    );
    assert_eq!(a.unwrap(), "alice");
    // no login uid: sudo's word, labelled
    let a = resolve_author(
        true,
        Some(u32::MAX),
        passwd,
        Some("1000"),
        Some("zed"),
        Some("flynn"),
        None,
    );
    assert_eq!(a.unwrap(), "alice (as reported by sudo)");
    let a = resolve_author(true, None, passwd, None, Some("zed"), None, None).unwrap();
    assert_eq!(a, "zed (as reported by sudo)");
    // flynn by sudo's say-so is refused; by his own login uid it is fine
    assert!(resolve_author(true, None, passwd, Some("1001"), None, None, None).is_err());
    assert!(resolve_author(true, None, passwd, None, Some("flynn"), None, None).is_err());
    assert_eq!(
        resolve_author(true, Some(1001), passwd, None, None, None, None).unwrap(),
        "flynn"
    );
    // his login uid with the same sudo uid is still flynn
    assert_eq!(
        resolve_author(
            true,
            Some(1001),
            passwd,
            Some("1001"),
            Some("flynn"),
            None,
            None
        )
        .unwrap(),
        "flynn"
    );
    // an agent started from his login and sudo'd to another user is not bare flynn
    assert_eq!(
        resolve_author(
            true,
            Some(1001),
            passwd,
            Some("1000"),
            Some("alice"),
            None,
            None
        )
        .unwrap(),
        "alice (sudo; login flynn)"
    );
    // and flynn by sudo over someone else's login is refused
    assert!(
        resolve_author(
            true,
            Some(1000),
            passwd,
            Some("1001"),
            Some("flynn"),
            None,
            None
        )
        .is_err()
    );
}

#[test]
fn a_socket_that_says_ok_without_a_record_id_is_not_a_record() {
    let t = Tmp::new();
    let (data, h) = serve(&t, "{\"ok\":true}");
    let uid = flynnos_mcp::hub::euid();
    let r = OwnerSocket {
        data,
        owner_uid: uid,
    }
    .record(&change());
    h.join().unwrap();
    assert!(r.unwrap_err().contains("not recorded"));
    let t = Tmp::new();
    let (data, h) = serve(&t, "{\"ok\":true,\"created\":[\"\"]}");
    let r = OwnerSocket {
        data,
        owner_uid: uid,
    }
    .record(&change());
    h.join().unwrap();
    assert!(r.is_err());
}

#[test]
fn a_socket_not_owned_by_the_expected_uid_is_refused() {
    let t = Tmp::new();
    let (data, h) = serve(&t, "{\"ok\":true,\"created\":[\"CP-1\"]}");
    // real use expects root (uid 0); this socket is the test user's
    let uid = flynnos_mcp::hub::euid();
    let r = OwnerSocket {
        data: data.clone(),
        owner_uid: uid.wrapping_add(1),
    }
    .record(&change());
    assert!(r.unwrap_err().contains("not owned"));
    // let the fake server finish
    let _ = std::os::unix::net::UnixStream::connect(flynnosd::owner::socket_path(&data));
    h.join().unwrap();
}

#[test]
fn recording_is_required_as_root_or_under_etc_flynnos() {
    let home = Path::new("/home/u/.config/flynnos/flynnos.toml");
    assert!(!recording_required(false, &[home]));
    assert!(recording_required(true, &[home]));
    assert!(recording_required(
        false,
        &[home, Path::new("/etc/flynnos/portal.toml")]
    ));
}

#[test]
fn unrecorded_is_marked_and_refused_while_the_ledger_answers() {
    assert_eq!(unrecorded_why("first setup"), "UNRECORDED: first setup");
    let t = Tmp::new();
    let none = t.path("none");
    assert!(
        check_unrecorded_allowed(&none, false)
            .unwrap_err()
            .contains("--yes")
    );
    check_unrecorded_allowed(&none, true).unwrap();
    let (data, h) = serve(&t, "{}");
    let r = check_unrecorded_allowed(&data, true).unwrap_err();
    assert!(r.contains("running"), "{r}");
    h.join().unwrap();
}

#[test]
fn the_first_record_says_applying_and_the_id_is_stored_with_the_generation() {
    let t = Tmp::new();
    let e = env(&t);
    live(&t, &e, "debug");
    std::fs::write(&e.targets.flynnosd, OLD).unwrap();
    let rec = Arc::new(Fake::default());
    let out = apply::apply(&e, &opts("x", &rec)).unwrap();
    assert_eq!(out.record_id.as_deref(), Some("CP-1"));
    let g = Store::new(&e.state_dir).load(1).unwrap();
    assert!(g.why.contains("[ledger CP-1]"), "{}", g.why);
    let ops = checkpoint_ops(&rec.seen.lock().unwrap()[0]).to_string();
    assert!(ops.contains("applying"), "{ops}");
}

#[test]
fn a_failed_write_after_the_record_gets_a_failed_follow_up() {
    if flynnos_platform::paths::running_as_root() {
        return; // root writes through a read-only dir
    }
    let t = Tmp::new();
    let e = env(&t);
    live(&t, &e, "debug");
    std::fs::write(&e.targets.flynnosd, OLD).unwrap();
    std::fs::set_permissions(t.path("etc"), std::fs::Permissions::from_mode(0o555)).unwrap();
    let rec = Arc::new(Fake::default());
    let r = apply::apply(&e, &opts("x", &rec));
    std::fs::set_permissions(t.path("etc"), std::fs::Permissions::from_mode(0o755)).unwrap();
    assert!(r.is_err());
    assert_eq!(std::fs::read_to_string(&e.targets.flynnosd).unwrap(), OLD);
    let seen = rec.seen.lock().unwrap();
    assert_eq!(seen.len(), 2, "applying, then failed");
    assert!(seen[0].failed.is_none());
    assert!(seen[1].failed.is_some());
    assert!(checkpoint_ops(&seen[1]).to_string().contains("FAILED"));
}

#[test]
fn a_rollback_record_names_the_generation_and_the_master_rewrite() {
    let t = Tmp::new();
    let e = env(&t);
    live(&t, &e, "info");
    std::fs::write(&e.targets.flynnosd, OLD).unwrap();
    let rec = Arc::new(Fake::default());
    apply::apply(&e, &opts("one", &rec)).unwrap();
    std::fs::write(&e.master, master("debug")).unwrap();
    apply::apply(&e, &opts("two", &rec)).unwrap();
    apply::rollback(&e, Some(1), &opts("back", &rec)).unwrap();
    let seen = rec.seen.lock().unwrap();
    let last = seen.last().unwrap();
    assert_eq!(last.rollback_of, Some(1));
    assert!(last.master_rewritten);
    let ops = checkpoint_ops(last).to_string();
    assert!(ops.contains("puts generation 1 back"), "{ops}");
    assert!(ops.contains("flynnos.toml is rewritten"), "{ops}");
}

#[test]
fn the_way_back_is_never_blocked_by_the_ledger() {
    let t = Tmp::new();
    let e = env(&t);
    live(&t, &e, "info");
    std::fs::write(&e.targets.flynnosd, OLD).unwrap();
    apply::apply(
        &e,
        &Opts {
            approved: true,
            now: 1,
            ..Opts::default()
        },
    )
    .unwrap();
    let down: Arc<dyn Recorder> = Arc::new(Fake {
        fail: true,
        ..Fake::default()
    });
    // a try that runs out: the deadman reverts even though the ledger is down
    std::fs::write(&e.master, master("debug")).unwrap();
    apply::apply(
        &e,
        &Opts {
            approved: true,
            now: 10,
            try_secs: Some(100),
            ..Opts::default()
        },
    )
    .unwrap();
    assert_eq!(
        apply::revert_due_with(&e, 500, Some(down.clone())).unwrap(),
        Some(3)
    );
    // revert-now with a working ledger records first; with it down it still goes back
    std::fs::write(&e.master, master("debug")).unwrap();
    apply::apply(
        &e,
        &Opts {
            approved: true,
            now: 600,
            try_secs: Some(100),
            ..Opts::default()
        },
    )
    .unwrap();
    let up = Arc::new(Fake::default());
    let up_dyn: Arc<dyn Recorder> = up.clone();
    assert!(
        apply::revert_now_with(&e, 610, Some(up_dyn))
            .unwrap()
            .is_some()
    );
    assert_eq!(up.seen.lock().unwrap().len(), 1);
    assert_eq!(up.seen.lock().unwrap()[0].kind, "revert");
    std::fs::write(&e.master, master("debug")).unwrap();
    apply::apply(
        &e,
        &Opts {
            approved: true,
            now: 700,
            try_secs: Some(100),
            ..Opts::default()
        },
    )
    .unwrap();
    assert!(
        apply::revert_now_with(&e, 710, Some(down))
            .unwrap()
            .is_some()
    );
}

#[test]
fn an_older_prev_with_another_mode_is_replaced_not_inherited() {
    let t = Tmp::new();
    let e = env(&t);
    live(&t, &e, "debug");
    std::fs::write(&e.targets.flynnosd, OLD).unwrap();
    std::fs::set_permissions(&e.targets.flynnosd, std::fs::Permissions::from_mode(0o640)).unwrap();
    let prev = t.path("etc/flynnosd.toml.prev");
    std::fs::write(&prev, "older").unwrap();
    std::fs::set_permissions(&prev, std::fs::Permissions::from_mode(0o666)).unwrap();
    // a planted link where .prev goes is replaced, never followed
    let other = t.path("other");
    std::fs::write(&other, "keep me").unwrap();
    std::fs::remove_file(&prev).unwrap();
    std::os::unix::fs::symlink(&other, &prev).unwrap();
    let rec = Arc::new(Fake::default());
    apply::apply(&e, &opts("x", &rec)).unwrap();
    assert_eq!(std::fs::read_to_string(&other).unwrap(), "keep me");
    let m = std::fs::symlink_metadata(&prev).unwrap();
    assert!(m.is_file());
    assert_eq!(m.permissions().mode() & 0o7777, 0o640);
    assert_eq!(std::fs::read_to_string(&prev).unwrap(), OLD);
    // a symlinked live file is never copied into .prev
    let link = t.path("etc/link.toml");
    std::os::unix::fs::symlink(&other, &link).unwrap();
    assert!(flynnos_config::store::keep_prev(&link, b"x").is_err());
    assert!(!t.path("etc/link.toml.prev").exists());
}

#[test]
fn the_preview_hides_an_old_secret_looking_value() {
    let t = Tmp::new();
    let e = env(&t);
    live(&t, &e, "info");
    let old = format!("{OLD}\n[ssh]\nbogus_token = \"hunter2hunter2\"\n");
    std::fs::write(&e.targets.flynnosd, old).unwrap();
    let p = apply::preview(&e).unwrap().render();
    assert!(p.contains("bogus_token"), "{p}");
    assert!(p.contains("(hidden)"), "{p}");
    assert!(!p.contains("hunter2"), "{p}");
}

#[test]
fn migrate_undo_dry_run_changes_nothing() {
    let t = Tmp::new();
    let flynnosd = t.path("flynnosd.toml");
    let master_path = t.path("flynnos.toml");
    std::fs::write(&flynnosd, OLD).unwrap();
    migrate::install(&job(&flynnosd, &master_path, None, "")).unwrap();
    assert_eq!(
        std::fs::metadata(&master_path)
            .unwrap()
            .permissions()
            .mode()
            & 0o7777,
        0o600
    );
    let before = std::fs::read_to_string(&master_path).unwrap();
    let plan = migrate::undo_plan(&job(&flynnosd, &master_path, None, "")).unwrap();
    assert!(plan.iter().any(|l| l.contains("set aside")), "{plan:?}");
    assert_eq!(std::fs::read_to_string(&master_path).unwrap(), before);
    assert!(!migrate::undone_path(&master_path).exists());
    assert_eq!(std::fs::read_to_string(&flynnosd).unwrap(), OLD);
    // a migrate whose master write fails sends the FAILED follow-up
    if !flynnos_platform::paths::running_as_root() {
        let t2 = Tmp::new();
        let f2 = t2.path("flynnosd.toml");
        std::fs::write(&f2, OLD).unwrap();
        std::fs::create_dir(t2.path("ro")).unwrap();
        let m2 = t2.path("ro/flynnos.toml");
        std::fs::set_permissions(t2.path("ro"), std::fs::Permissions::from_mode(0o555)).unwrap();
        let rec = Fake::default();
        let r = migrate::install(&job(&f2, &m2, Some(&rec), "x"));
        std::fs::set_permissions(t2.path("ro"), std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(r.is_err());
        let seen = rec.seen.lock().unwrap();
        assert_eq!(seen.len(), 2);
        assert!(seen[1].failed.is_some());
        assert!(!migrate::pre_migrate_path(&f2).exists());
    }
}

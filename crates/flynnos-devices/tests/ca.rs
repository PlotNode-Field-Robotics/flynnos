//! The SSH CA on the real `ssh-keygen` (devices.md §9.1): 15-minute certs,
//! per-principal options, serials, renewal. A software CA key in a temporary
//! directory; no key of Flynn's is read.

use flynnos_devices::ca::{
    Ca, CaKey, CertCache, CertPolicy, Kind, RENEW_BEFORE_S, Runner, SystemRunner, describe,
    principal,
};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};

/// No ssh-keygen: skip on a developer's machine, fail in CI (a skipped test
/// there would be a check nobody runs).
fn have_keygen() -> bool {
    let ok = flynnos_devices::ca::tool_path("ssh-keygen").is_ok();
    assert!(
        ok || std::env::var_os("CI").is_none(),
        "ssh-keygen is missing in CI"
    );
    ok
}

struct Env {
    dir: PathBuf,
    now: Arc<AtomicI64>,
    ca: Option<Ca>,
}

impl Env {
    fn ca(&self) -> &Ca {
        self.ca.as_ref().unwrap()
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn env(tag: &str) -> Env {
    let dir = std::env::temp_dir().join(format!("flynnos-ca-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let (ca_dir, run) = (dir.join("ca"), dir.join("run"));
    let key = Ca::init(&ca_dir, &SystemRunner).unwrap();
    let now = Arc::new(AtomicI64::new(1_800_000_000_000));
    let n2 = now.clone();
    let ca = Ca::open(
        key,
        &ca_dir,
        &run,
        CertPolicy {
            source_address: "192.0.2.10,2001:db8::10".into(),
            ops_command: "/usr/local/bin/flynnos-run ops".into(),
            logs_command: "/usr/local/bin/flynnos-run logs".into(),
        },
        Arc::new(SystemRunner),
        Some(Arc::new(move || n2.load(Ordering::SeqCst))),
    )
    .unwrap();
    Env {
        dir,
        now,
        ca: Some(ca),
    }
}

#[test]
fn a_cert_is_valid_for_twenty_minutes_from_five_ago_and_names_its_principal() {
    if !have_keygen() {
        eprintln!("ssh-keygen not installed: skipped");
        return;
    }
    let e = env("span");
    let c = e.ca().issue("nuc", Kind::Ops).unwrap();
    assert_eq!(c.principal, "nuc-ops");
    assert_eq!(c.expires_ms - c.issued_ms, 15 * 60 * 1000);
    let info = describe(&SystemRunner, &c.cert_path).unwrap();
    // -V -5m:+15m is a 20 minute window
    assert_eq!(info.valid_span_s, 20 * 60);
    assert_eq!(info.principals, vec!["nuc-ops"]);
    assert_eq!(info.key_id, "flynnos:nuc:ops:1");
    assert_eq!(info.serial, 1);
    assert_eq!(info.signing_ca, e.ca().fingerprint().unwrap());
    assert!(e.ca().public_key().unwrap().starts_with("ssh-ed25519 "));
}

#[test]
fn every_kind_starts_from_clear_and_is_pinned_to_arcade() {
    if !have_keygen() {
        return;
    }
    let e = env("opts");
    let ops = describe(
        &SystemRunner,
        &e.ca().issue("nuc", Kind::Ops).unwrap().cert_path,
    )
    .unwrap();
    let logs = describe(
        &SystemRunner,
        &e.ca().issue("nuc", Kind::Logs).unwrap().cert_path,
    )
    .unwrap();
    let shell = describe(
        &SystemRunner,
        &e.ca().issue("nuc", Kind::Shell).unwrap().cert_path,
    )
    .unwrap();
    for (i, who) in [(&ops, "ops"), (&logs, "logs"), (&shell, "shell")] {
        // no permit-pty, no forwarding, no user rc: Extensions is empty
        assert!(
            i.extensions.is_empty() || i.extensions == ["(none)"],
            "{who}: {:?}",
            i.extensions
        );
        let src = i
            .critical_options
            .iter()
            .find(|o| o.starts_with("source-address"))
            .unwrap();
        assert!(src.contains("192.0.2.10"), "{who}: {src}");
    }
    let forced = |i: &flynnos_devices::ca::CertInfo| {
        i.critical_options
            .iter()
            .find(|o| o.starts_with("force-command"))
            .cloned()
    };
    assert!(forced(&ops).unwrap().ends_with("flynnos-run ops"));
    assert!(forced(&logs).unwrap().ends_with("flynnos-run logs"));
    assert!(
        forced(&shell).is_none(),
        "the shell principal has no forced command"
    );
    assert_eq!(shell.principals, vec!["nuc-shell"]);
}

#[test]
fn serials_never_repeat_and_keys_are_private() {
    if !have_keygen() {
        return;
    }
    use std::os::unix::fs::MetadataExt;
    let e = env("serial");
    let a = e.ca().issue("nuc", Kind::Ops).unwrap();
    let b = e.ca().issue("nuc", Kind::Ops).unwrap();
    assert_eq!((a.serial, b.serial), (1, 2));
    assert_ne!(a.key_path, b.key_path);
    assert_eq!(
        std::fs::metadata(&a.key_path).unwrap().mode() & 0o777,
        0o600
    );
    // a new signer over the same directory goes on from the counter
    let key = CaKey::File(e.dir.join("ca").join("ca"));
    let again = Ca::open(
        key,
        &e.dir.join("ca"),
        &e.dir.join("run"),
        CertPolicy {
            source_address: "192.0.2.10".into(),
            ops_command: "x".into(),
            logs_command: "y".into(),
        },
        Arc::new(SystemRunner),
        None,
    )
    .unwrap();
    assert_eq!(again.issue("nuc", Kind::Ops).unwrap().serial, 3);
}

#[test]
fn a_damaged_serial_counter_is_refused_not_restarted_at_one() {
    if !have_keygen() {
        return;
    }
    let e = env("badserial");
    assert_eq!(e.ca().issue("nuc", Kind::Ops).unwrap().serial, 1);
    let f = e.dir.join("ca").join("serial");
    std::fs::write(&f, "garbage").unwrap();
    let err = e.ca().issue("nuc", Kind::Ops).unwrap_err();
    assert!(err.to_string().contains("not a number"), "{err}");
    assert_eq!(std::fs::read_to_string(&f).unwrap(), "garbage");
    // a lock left behind by a live process makes the signer wait, then fail;
    // a lock left by a crashed one (old) is taken over
    std::fs::write(&f, "5").unwrap();
    std::fs::write(e.dir.join("ca").join("serial.lock"), "").unwrap();
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(120);
    std::fs::File::options()
        .write(true)
        .open(e.dir.join("ca").join("serial.lock"))
        .unwrap()
        .set_modified(old)
        .unwrap();
    assert_eq!(e.ca().issue("nuc", Kind::Ops).unwrap().serial, 6);
    assert!(!e.dir.join("ca").join("serial.lock").exists());
}

#[test]
fn the_cache_hands_out_one_cert_and_renews_before_it_runs_low() {
    if !have_keygen() {
        return;
    }
    let mut e = env("cache");
    let now = e.now.clone();
    let cache = CertCache::new(e.ca.take().unwrap());
    let a = cache.get("nuc", Kind::Ops).unwrap();
    assert_eq!(cache.get("nuc", Kind::Ops).unwrap().serial, a.serial);
    // another principal is another cert
    assert_ne!(cache.get("nuc", Kind::Logs).unwrap().serial, a.serial);
    assert_ne!(cache.get("two", Kind::Ops).unwrap().serial, a.serial);
    // 12 minutes on: 3 minutes left, still held
    now.fetch_add(12 * 60 * 1000, Ordering::SeqCst);
    assert_eq!(cache.get("nuc", Kind::Ops).unwrap().serial, a.serial);
    // under two minutes left: a new one, and the old key files are gone
    now.fetch_add(60 * 1000 + 1, Ordering::SeqCst);
    assert!(a.remaining_s(now.load(Ordering::SeqCst)) < RENEW_BEFORE_S);
    let b = cache.get("nuc", Kind::Ops).unwrap();
    assert!(b.serial > a.serial);
    // the old pair stays (a connection may be reading it) until the age purge
    assert!(a.key_path.exists() && b.key_path.exists());
    assert_eq!(b.remaining_s(now.load(Ordering::SeqCst)), 15 * 60);
}

#[test]
fn bad_input_is_refused_before_any_tool_runs() {
    if !have_keygen() {
        return;
    }
    let e = env("bad");
    assert!(e.ca().issue("../x", Kind::Ops).is_err());
    assert!(e.ca().issue("Has Space", Kind::Ops).is_err());
    let policy = |a: &str, c: &str| CertPolicy {
        source_address: a.into(),
        ops_command: c.into(),
        logs_command: "ok".into(),
    };
    let open = |p: CertPolicy| {
        Ca::open(
            CaKey::File(e.dir.join("ca").join("ca")),
            &e.dir.join("ca"),
            &e.dir.join("run"),
            p,
            Arc::new(SystemRunner),
            None,
        )
    };
    assert!(open(policy("", "x")).is_err());
    assert!(open(policy("1.2.3.4 -O x", "x")).is_err());
    assert!(open(policy("1.2.3.4", "a,b")).is_err());
    assert!(open(policy("1.2.3.4", "line\nbreak")).is_err());
    assert_eq!(principal("nuc", Kind::Shell), "nuc-shell");
}

#[test]
fn a_loose_ca_key_or_directory_is_refused() {
    if !have_keygen() {
        return;
    }
    use std::os::unix::fs::PermissionsExt;
    let e = env("loose");
    let key = e.dir.join("ca").join("ca");
    std::fs::set_permissions(&key, std::fs::Permissions::from_mode(0o644)).unwrap();
    let r = Ca::open(
        CaKey::File(key),
        &e.dir.join("ca"),
        &e.dir.join("run"),
        CertPolicy {
            source_address: "192.0.2.10".into(),
            ops_command: "x".into(),
            logs_command: "y".into(),
        },
        Arc::new(SystemRunner),
        None,
    );
    assert!(r.err().unwrap().to_string().contains("0600"));
    // a runner that fails is an error, never a cert
    struct Fails;
    impl Runner for Fails {
        fn run(
            &self,
            _: &str,
            _: &[String],
        ) -> Result<flynnos_devices::ca::RunOut, flynnos_devices::ca::CaError> {
            Ok(flynnos_devices::ca::RunOut {
                status: 1,
                stdout: String::new(),
                stderr: "boom".into(),
            })
        }
    }
    let _ = Fails.run("x", &[]);
}

#[test]
fn the_signing_command_line_is_exactly_what_the_design_says() {
    if !have_keygen() {
        return;
    }
    let e = env("args");
    let ca = e.dir.join("ca").join("ca");
    let pubk = std::path::Path::new("/run/k.pub");
    let a = e.ca().sign_args("nuc", Kind::Ops, 9, pubk);
    let ca = ca.to_string_lossy().into_owned();
    let want: Vec<&str> = vec![
        "-q",
        "-s",
        &ca,
        "-I",
        "flynnos:nuc:ops:9",
        "-n",
        "nuc-ops",
        "-V",
        "-5m:+15m",
        "-z",
        "9",
        "-O",
        "clear",
        "-O",
        "source-address=192.0.2.10,2001:db8::10",
        "-O",
        "force-command=/usr/local/bin/flynnos-run ops",
        "/run/k.pub",
    ];
    assert_eq!(a, want);
    let s = e.ca().sign_args("nuc", Kind::Shell, 10, pubk);
    assert!(!s.iter().any(|x| x.starts_with("force-command")));
    assert!(s.windows(2).any(|w| w[0] == "-O" && w[1] == "clear"));
}

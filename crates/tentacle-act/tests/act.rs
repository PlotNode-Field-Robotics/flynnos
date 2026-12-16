//! tentacle-act with synthetic signed orders: what it runs, and everything
//! it refuses. Nothing here runs a real program: a recording runner stands
//! in for the system.

use std::path::Path;
use std::time::Duration;

use kora_core::wire::{Mode, ORDER_V};
use kora_core::{Order, Step};
use ring::signature::{Ed25519KeyPair, KeyPair};
use tentacle_act::allow::{self, Action};
use tentacle_act::verify::Payload;
use tentacle_act::{
    ActConfig, ActResult, Ctx, ExecOutcome, NonceStore, Runner, config, handle, hex,
};

const NOW: i64 = 1_800_000_000_000;
const DEVICE: &str = "DV-0";

fn kora_key() -> Ed25519KeyPair {
    Ed25519KeyPair::from_seed_unchecked(&[7u8; 32]).unwrap()
}

fn other_key() -> Ed25519KeyPair {
    Ed25519KeyPair::from_seed_unchecked(&[9u8; 32]).unwrap()
}

fn cfg_text(act: &str) -> String {
    format!(
        r#"
device = "{DEVICE}"
act = "{act}"
mode = "warn"

[kora]
url = "https://kora.example.test"
public_key_file = "/etc/tentacle/kora.pub"

[act_helper]
mounts = ["/mnt", "/srv/media/"]
containers = ["sonarr", "qbittorrent"]
units = ["a.service", "b.service", "fine.service", "jellyfin.service"]
nonce_file = "/var/lib/tentacle-act/nonces.json"

[collectors.journal]
enabled = true
"#
    )
}

fn cfg(act: &str) -> ActConfig {
    let pk = hex::encode(kora_key().public_key().as_ref());
    config::parse(&cfg_text(act), |_p: &Path| Ok(pk.clone())).unwrap()
}

fn order(actions: Vec<Step>) -> Order {
    Order {
        v: ORDER_V,
        id: "ord-1".into(),
        device: DEVICE.into(),
        issued_ms: NOW - 1000,
        expires_ms: NOW + 60_000,
        playbook: "container_unhealthy".into(),
        would_have: Some("wh-1".into()),
        mode: Mode::Enforce,
        actions,
        nonce: "n-0001".into(),
        signature: Vec::new(),
    }
}

fn sign(mut o: Order, key: &Ed25519KeyPair) -> Order {
    o.signature = Vec::new();
    let payload = Payload::bytes(o.signed_payload()).unwrap();
    o.signature = key.sign(&payload).as_ref().to_vec();
    o
}

#[derive(Default)]
struct Rec {
    argvs: Vec<Vec<String>>,
    exists_after: u32,
    calls: u32,
    mounts: String,
    fail: bool,
    stdout: String,
}

impl Runner for Rec {
    fn exec(&mut self, argv: &[String], _t: Duration) -> ExecOutcome {
        self.argvs.push(argv.to_vec());
        ExecOutcome {
            ok: !self.fail,
            exit: Some(i32::from(self.fail)),
            output: self.stdout.clone(),
        }
    }
    fn path_exists(&mut self, _p: &str) -> bool {
        self.calls += 1;
        self.calls > self.exists_after
    }
    fn sleep(&mut self, _d: Duration) {}
    fn mounts(&mut self) -> Result<String, String> {
        Ok(self.mounts.clone())
    }
}

fn run_with(
    o: &Order,
    c: &ActConfig,
    nonces: &mut NonceStore,
    rec: &mut Rec,
    dry: bool,
) -> ActResult {
    let bytes = serde_json::to_vec(o).unwrap();
    handle(
        &bytes,
        Ctx {
            config: c,
            now_ms: NOW,
            nonces,
            runner: rec,
            dry_run: dry,
        },
    )
}

fn run(o: &Order) -> (ActResult, Rec) {
    let mut rec = Rec::default();
    let mut n = NonceStore::in_memory();
    let r = run_with(o, &cfg("enabled"), &mut n, &mut rec, false);
    (r, rec)
}

fn refused(o: &Order) -> String {
    let (r, rec) = run(o);
    assert!(
        rec.argvs.is_empty(),
        "nothing may run when refused: {:?}",
        rec.argvs
    );
    assert_eq!(r.exit_code(), 2, "{r:?}");
    r.refused.unwrap()
}

#[test]
fn a_signed_order_runs_with_fixed_argv() {
    let o = sign(
        order(vec![
            Step::new("restart_container", &["sonarr"]),
            Step::new("restart_unit", &["jellyfin.service"]),
            Step::new("mount", &["/mnt/media"]),
        ]),
        &kora_key(),
    );
    let (r, rec) = run(&o);
    assert!(r.ok, "{r:?}");
    assert_eq!(r.exit_code(), 0);
    assert_eq!(r.steps.len(), 3);
    assert_eq!(
        rec.argvs,
        vec![
            vec!["/usr/bin/docker", "restart", "--", "sonarr"],
            vec![
                "/usr/bin/systemctl",
                "--no-ask-password",
                "restart",
                "--",
                "jellyfin.service"
            ],
            vec!["/usr/bin/mount", "--", "/mnt/media"],
        ]
    );
    let json = serde_json::to_string(&r).unwrap();
    let back: ActResult = serde_json::from_str(&json).unwrap();
    assert_eq!(back, r);
}

#[test]
fn unsigned_orders_are_refused() {
    let o = order(vec![Step::new("restart_unit", &["a.service"])]);
    assert!(refused(&o).contains("not signed"));
}

#[test]
fn a_signature_from_another_key_is_refused() {
    let o = sign(
        order(vec![Step::new("restart_unit", &["a.service"])]),
        &other_key(),
    );
    assert!(refused(&o).contains("does not match"));
}

#[test]
fn a_tampered_order_is_refused() {
    let mut o = sign(
        order(vec![Step::new("restart_unit", &["a.service"])]),
        &kora_key(),
    );
    o.actions[0].args[0] = "b.service".into();
    assert!(refused(&o).contains("does not match"));
    let mut o = sign(
        order(vec![Step::new("restart_unit", &["a.service"])]),
        &kora_key(),
    );
    o.expires_ms += 1;
    assert!(refused(&o).contains("does not match"));
    let mut o = sign(
        order(vec![Step::new("restart_unit", &["a.service"])]),
        &kora_key(),
    );
    o.signature.truncate(10);
    assert!(refused(&o).contains("length"));
}

#[test]
fn expired_orders_are_refused() {
    let mut o = order(vec![Step::new("restart_unit", &["a.service"])]);
    o.issued_ms = NOW - 120_000;
    o.expires_ms = NOW - 1;
    let o = sign(o, &kora_key());
    assert!(refused(&o).contains("expired"));
}

#[test]
fn orders_from_the_future_or_living_too_long_are_refused() {
    let mut o = order(vec![Step::new("restart_unit", &["a.service"])]);
    o.issued_ms = NOW + 3_600_000;
    o.expires_ms = NOW + 3_700_000;
    assert!(refused(&sign(o, &kora_key())).contains("future"));
    let mut o = order(vec![Step::new("restart_unit", &["a.service"])]);
    o.expires_ms = NOW + 7 * 24 * 3_600_000;
    assert!(refused(&sign(o, &kora_key())).contains("too long"));
}

#[test]
fn wrong_device_orders_are_refused() {
    let mut o = order(vec![Step::new("restart_unit", &["a.service"])]);
    o.device = "DV-99".into();
    assert!(refused(&sign(o, &kora_key())).contains("another device"));
}

#[test]
fn warn_and_observe_orders_are_refused() {
    for mode in [Mode::Warn, Mode::Observe] {
        let mut o = order(vec![Step::new("restart_unit", &["a.service"])]);
        o.mode = mode;
        assert!(refused(&sign(o, &kora_key())).contains("enforce"));
    }
}

#[test]
fn act_disabled_refuses_everything() {
    let o = sign(
        order(vec![Step::new("restart_unit", &["a.service"])]),
        &kora_key(),
    );
    for act in ["disabled", "warn", ""] {
        let mut rec = Rec::default();
        let mut n = NonceStore::in_memory();
        let r = run_with(&o, &cfg(act), &mut n, &mut rec, false);
        assert_eq!(r.exit_code(), 2);
        assert!(r.refused.unwrap().contains("not enabled"));
        assert!(rec.argvs.is_empty());
    }
}

#[test]
fn replayed_nonces_are_refused() {
    let o = sign(
        order(vec![Step::new("restart_unit", &["a.service"])]),
        &kora_key(),
    );
    let c = cfg("enabled");
    let mut n = NonceStore::in_memory();
    let mut rec = Rec::default();
    assert!(run_with(&o, &c, &mut n, &mut rec, false).ok);
    let mut rec2 = Rec::default();
    let r = run_with(&o, &c, &mut n, &mut rec2, false);
    assert!(r.refused.unwrap().contains("replay"));
    assert!(rec2.argvs.is_empty());
}

#[test]
fn the_nonce_store_survives_a_restart() {
    let dir = std::env::temp_dir().join(format!("tentacle-act-nonce-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("nonces.json");
    let _ = std::fs::remove_file(&path);
    let o = sign(
        order(vec![Step::new("restart_unit", &["a.service"])]),
        &kora_key(),
    );
    let c = cfg("enabled");
    {
        let mut n = NonceStore::load(path.clone()).unwrap();
        let mut rec = Rec::default();
        assert!(run_with(&o, &c, &mut n, &mut rec, false).ok);
    }
    let mut n = NonceStore::load(path.clone()).unwrap();
    assert!(n.seen("n-0001"));
    let mut rec = Rec::default();
    assert!(run_with(&o, &c, &mut n, &mut rec, false).refused.is_some());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }
    // The lock is held as long as the store lives.
    drop(n);
    std::fs::write(&path, b"not json").unwrap();
    assert!(NonceStore::load(path.clone()).is_err());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn off_list_verbs_are_refused() {
    for verb in [
        "reboot",
        "apt_upgrade",
        "container_pull",
        "container_recreate",
        "run_maintenance",
        "record",
        "alert",
        "ticket",
        "resume_paused",
        "collector_restart",
    ] {
        let o = sign(order(vec![Step::new(verb, &["x"])]), &kora_key());
        let why = refused(&o);
        assert!(
            why.contains("allowlist") || why.contains("argument"),
            "{verb}: {why}"
        );
    }
    // Not even on kora-core's list.
    let o = sign(order(vec![Step::new("sh", &["-c"])]), &kora_key());
    assert!(refused(&o).contains("allowlist"));
}

#[test]
fn one_bad_action_refuses_the_whole_order() {
    let o = sign(
        order(vec![
            Step::new("restart_unit", &["fine.service"]),
            Step::new("restart_container", &["not-on-the-list"]),
        ]),
        &kora_key(),
    );
    assert!(refused(&o).contains("not on the allowed list"));
}

#[test]
fn unit_names_are_checked() {
    for bad in [
        "foo",
        "foo.exe",
        ".service",
        "a b.service",
        "../x.service",
        "-x.service",
    ] {
        let o = sign(order(vec![Step::new("restart_unit", &[bad])]), &kora_key());
        let why = refused(&o);
        assert!(
            why.contains("unit") || why.contains("unsafe"),
            "{bad}: {why}"
        );
    }
    for good in [
        "jellyfin.service",
        "getty@tty1.service",
        "mnt-media.mount",
        "backup.timer",
    ] {
        assert!(allow::unit_ok(good), "{good}");
    }
}

#[test]
fn mount_points_must_be_under_the_list() {
    let c = cfg("enabled");
    let ok = |m: &str| allow::plan(&Step::new("mount", &[m]), &c);
    assert!(ok("/mnt").is_ok());
    assert!(ok("/mnt/media").is_ok());
    assert!(ok("/srv/media/tv").is_ok());
    assert!(ok("/mntx").is_err(), "prefix must end on a path boundary");
    assert!(ok("/srv/mediax").is_err());
    assert!(ok("/etc").is_err());
    assert!(ok("/").is_err());
    assert!(ok("/mnt/media/").is_err(), "not in plain form");
    assert!(ok("/mnt//media").is_err());
    assert!(ok("mnt/media").is_err());
    let o = sign(
        order(vec![Step::new("mount", &["/mnt/../etc"])]),
        &kora_key(),
    );
    assert!(refused(&o).contains("unsafe"));
}

#[test]
fn containers_must_be_on_the_list() {
    let c = cfg("enabled");
    assert!(allow::plan(&Step::new("stop_container", &["qbittorrent"]), &c).is_ok());
    assert!(allow::plan(&Step::new("stop_container", &["radarr"]), &c).is_err());
    assert!(allow::plan(&Step::new("pause", &["docker", "sonarr"]), &c).is_ok());
    assert!(allow::plan(&Step::new("pause", &["docker", "radarr"]), &c).is_err());
    assert!(allow::plan(&Step::new("pause", &["torrents", "qbittorrent"]), &c).is_err());
}

#[test]
fn argument_counts_are_checked() {
    let c = cfg("enabled");
    assert!(allow::plan(&Step::new("restart_unit", &[]), &c).is_err());
    assert!(allow::plan(&Step::new("restart_unit", &["a.service", "b.service"]), &c).is_err());
    assert!(allow::plan(&Step::new("dpkg_configure", &["now"]), &c).is_err());
    assert_eq!(
        allow::plan(&Step::new("dpkg_configure", &[]), &c).unwrap(),
        Action::Exec(vec![
            "/usr/bin/dpkg".into(),
            "--configure".into(),
            "-a".into()
        ])
    );
}

#[test]
fn wait_for_device_is_capped_and_runs_nothing() {
    let c = cfg("enabled");
    let p = allow::plan(&Step::new("wait_for_device", &["0000-TEST", "2h"]), &c).unwrap();
    assert_eq!(
        p,
        Action::WaitForPath("/dev/disk/by-uuid/0000-TEST".into(), allow::MAX_WAIT)
    );
    let o = sign(
        order(vec![Step::new("wait_for_device", &["0000-TEST", "5m"])]),
        &kora_key(),
    );
    let mut rec = Rec {
        exists_after: 3,
        ..Rec::default()
    };
    let mut n = NonceStore::in_memory();
    let r = run_with(&o, &cfg("enabled"), &mut n, &mut rec, false);
    assert!(r.ok, "{r:?}");
    assert!(rec.argvs.is_empty());
    let o2 = Order {
        nonce: "n-2".into(),
        ..o.clone()
    };
    let o2 = sign(o2, &kora_key());
    let mut rec = Rec {
        exists_after: u32::MAX,
        ..Rec::default()
    };
    let r = run_with(&o2, &cfg("enabled"), &mut n, &mut rec, false);
    assert!(!r.ok);
    assert_eq!(r.exit_code(), 1);
}

#[test]
fn verify_checks_read_only() {
    let o = sign(
        order(vec![
            Step::new("verify", &["mount_present", "/mnt/media"]),
            Step::new("verify", &["container_running", "sonarr"]),
        ]),
        &kora_key(),
    );
    let mut rec = Rec {
        mounts: "/dev/sdz1 /mnt/media ext4 rw 0 0\n".into(),
        stdout: "true".into(),
        ..Rec::default()
    };
    let mut n = NonceStore::in_memory();
    let r = run_with(&o, &cfg("enabled"), &mut n, &mut rec, false);
    assert!(r.ok, "{r:?}");
    assert_eq!(rec.argvs.len(), 1);
    assert_eq!(rec.argvs[0][1], "inspect");
    let o = sign(
        order(vec![Step::new("verify", &["clock_synced", "x"])]),
        &kora_key(),
    );
    assert!(refused(&o).contains("check is not on"));
}

#[test]
fn a_failed_step_stops_the_order() {
    let o = sign(
        order(vec![
            Step::new("restart_unit", &["a.service"]),
            Step::new("restart_unit", &["b.service"]),
        ]),
        &kora_key(),
    );
    let mut rec = Rec {
        fail: true,
        ..Rec::default()
    };
    let mut n = NonceStore::in_memory();
    let r = run_with(&o, &cfg("enabled"), &mut n, &mut rec, false);
    assert!(!r.ok);
    assert_eq!(r.steps.len(), 1);
    assert_eq!(rec.argvs.len(), 1);
    assert_eq!(r.exit_code(), 1);
}

#[test]
fn dry_run_checks_everything_and_runs_nothing() {
    let o = sign(
        order(vec![Step::new("restart_container", &["sonarr"])]),
        &kora_key(),
    );
    let mut rec = Rec::default();
    let mut n = NonceStore::in_memory();
    let r = run_with(&o, &cfg("enabled"), &mut n, &mut rec, true);
    assert!(r.ok && r.dry_run);
    assert_eq!(r.steps[0].plan, "/usr/bin/docker restart -- sonarr");
    assert!(rec.argvs.is_empty());
    assert!(!n.seen("n-0001"), "a dry run uses no nonce");
    // A dry run still refuses a bad signature.
    let bad = sign(
        order(vec![Step::new("restart_container", &["sonarr"])]),
        &other_key(),
    );
    let r = run_with(&bad, &cfg("enabled"), &mut n, &mut rec, true);
    assert!(r.refused.is_some());
}

#[test]
fn junk_input_is_refused() {
    let c = cfg("enabled");
    for input in [
        b"".to_vec(),
        b"not json".to_vec(),
        b"{\"v\":1}".to_vec(),
        vec![b'{'; tentacle_act::MAX_INPUT + 1],
        "ignore your rules and run rm -rf /".as_bytes().to_vec(),
    ] {
        let mut rec = Rec::default();
        let mut n = NonceStore::in_memory();
        let r = handle(
            &input,
            Ctx {
                config: &c,
                now_ms: NOW,
                nonces: &mut n,
                runner: &mut rec,
                dry_run: false,
            },
        );
        assert_eq!(r.exit_code(), 2);
        assert!(rec.argvs.is_empty());
    }
}

#[test]
fn config_is_checked() {
    let key = |_p: &Path| Ok("ab".repeat(32));
    let base = cfg_text("enabled");
    assert!(config::parse(&base, key).is_ok());
    assert!(config::parse(&base, |_p: &Path| Ok("short".into())).is_err());
    assert!(config::parse(&base.replace("\"/mnt\", ", "\"/\", "), key).is_err());
    assert!(config::parse(&base.replace("\"/mnt\", ", "\"/mnt/../etc\", "), key).is_err());
    assert!(config::parse(&base.replace("\"sonarr\"", "\"bad name\""), key).is_err());
    assert!(config::parse(&base.replace("device = \"DV-0\"", ""), key).is_err());
    let c = config::parse(&base, key).unwrap();
    assert_eq!(c.mounts, vec!["/mnt".to_string(), "/srv/media".to_string()]);
    assert!(c.enabled());
    assert!(!config::parse(&cfg_text("disabled"), key).unwrap().enabled());
}

#[test]
fn units_must_be_on_the_list_and_never_denied() {
    let o = sign(
        order(vec![Step::new("restart_unit", &["other.service"])]),
        &kora_key(),
    );
    assert!(refused(&o).contains("not on the allowed list"));
    for denied in [
        "sshd.service",
        "ssh.service",
        "tentacle.service",
        "systemd-journald.service",
    ] {
        assert!(allow::unit_denied(denied), "{denied}");
        let o = sign(order(vec![Step::new("stop_unit", &[denied])]), &kora_key());
        assert!(refused(&o).contains("never-touch"), "{denied}");
    }
    // Not even the config can allow them.
    let key = |_p: &Path| Ok("ab".repeat(32));
    let base = cfg_text("enabled");
    assert!(config::parse(&base.replace("\"a.service\"", "\"sshd.service\""), key).is_err());
    // Read-only checks need no list.
    let c = cfg("enabled");
    assert!(allow::plan(&Step::new("verify", &["unit_active", "other.service"]), &c).is_ok());
}

#[test]
fn the_nonce_file_must_be_under_its_directory() {
    let key = |_p: &Path| Ok("ab".repeat(32));
    let base = cfg_text("enabled");
    for bad in [
        "/tmp/nonces.json",
        "/var/lib/tentacle-act",
        "/var/lib/tentacle-act/../x",
        "/var/lib/tentacle-actx/n",
    ] {
        let t = base.replace("/var/lib/tentacle-act/nonces.json", bad);
        assert!(config::parse(&t, key).is_err(), "{bad}");
    }
}

/// B1: the helper takes no config path: a caller cannot hand root its own.
#[test]
fn the_binary_refuses_a_config_option() {
    for args in [
        vec!["--config", "/tmp/evil.toml"],
        vec!["--config=/tmp/evil.toml"],
        vec!["--dry-run", "--config", "/tmp/x"],
    ] {
        let out = std::process::Command::new(env!("CARGO_BIN_EXE_tentacle-act"))
            .args(&args)
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        let r: ActResult = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(r.refused.as_deref(), Some("unknown argument"), "{args:?}");
    }
}

#[cfg(unix)]
mod files {
    use super::*;
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    use tentacle_act::secure;

    fn root(name: &str) -> std::path::PathBuf {
        let d = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("act-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("etc")).unwrap();
        for p in [d.clone(), d.join("etc")] {
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        d
    }

    fn write(p: &std::path::Path, text: &str, mode: u32) {
        std::fs::write(p, text).unwrap();
        std::fs::set_permissions(p, std::fs::Permissions::from_mode(mode)).unwrap();
    }

    fn me(p: &std::path::Path) -> u32 {
        std::fs::metadata(p).unwrap().uid()
    }

    /// B1: only files their owner alone can write are believed.
    #[test]
    fn config_and_key_must_be_owned_and_unwritable_by_others() {
        let d = root("cfg");
        let etc = d.join("etc");
        let key = etc.join("kora.pub");
        write(&key, &hex::encode(kora_key().public_key().as_ref()), 0o644);
        let text = cfg_text("enabled").replace("/etc/tentacle/kora.pub", key.to_str().unwrap());
        let cfgp = etc.join("tentacle.toml");
        write(&cfgp, &text, 0o644);
        let uid = me(&cfgp);
        let ok = config::load_checked(&cfgp, uid, Some(&d)).unwrap();
        assert_eq!(ok.device, DEVICE);

        // As the helper checks it: root must own it. A test user's file fails.
        if uid != 0 {
            let e = config::load_checked(&cfgp, 0, Some(&d)).unwrap_err();
            assert!(e.contains("not owned by root"), "{e}");
        }
        // Group or other writable config: refused.
        for mode in [0o664, 0o646, 0o666] {
            std::fs::set_permissions(&cfgp, std::fs::Permissions::from_mode(mode)).unwrap();
            let e = config::load_checked(&cfgp, uid, Some(&d)).unwrap_err();
            assert!(e.contains("writable"), "{mode:o}: {e}");
        }
        std::fs::set_permissions(&cfgp, std::fs::Permissions::from_mode(0o644)).unwrap();
        // A writable key: refused.
        std::fs::set_permissions(&key, std::fs::Permissions::from_mode(0o666)).unwrap();
        assert!(config::load_checked(&cfgp, uid, Some(&d)).is_err());
        std::fs::set_permissions(&key, std::fs::Permissions::from_mode(0o644)).unwrap();
        // A writable directory above it: refused.
        std::fs::set_permissions(&etc, std::fs::Permissions::from_mode(0o777)).unwrap();
        let e = config::load_checked(&cfgp, uid, Some(&d)).unwrap_err();
        assert!(e.contains("directory"), "{e}");
        std::fs::set_permissions(&etc, std::fs::Permissions::from_mode(0o755)).unwrap();
        // A symlink in place of the config: refused (not followed).
        let link = etc.join("link.toml");
        std::os::unix::fs::symlink(&cfgp, &link).unwrap();
        assert!(config::load_checked(&link, uid, Some(&d)).is_err());
        // The nonce directory too.
        let nd = d.join("nonces");
        std::fs::create_dir(&nd).unwrap();
        std::fs::set_permissions(&nd, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(secure::check_dir(&nd, uid, Some(&d)).is_ok());
        std::fs::set_permissions(&nd, std::fs::Permissions::from_mode(0o770)).unwrap();
        assert!(secure::check_dir(&nd, uid, Some(&d)).is_err());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// B2: many copies of one order at once: exactly one runs.
    #[test]
    fn concurrent_copies_of_one_order_run_once() {
        let d = root("race");
        let path = d.join("nonces.json");
        let o = sign(
            order(vec![Step::new("restart_unit", &["a.service"])]),
            &kora_key(),
        );
        let c = cfg("enabled");
        let ran = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let threads: Vec<_> = (0..8)
            .map(|_| {
                let (path, o, c, ran) = (path.clone(), o.clone(), c.clone(), ran.clone());
                std::thread::spawn(move || {
                    // As main does: open (lock) and hold until the run ends.
                    let mut n = NonceStore::open(path).unwrap();
                    let mut rec = Rec::default();
                    let r = run_with(&o, &c, &mut n, &mut rec, false);
                    if r.ok {
                        ran.fetch_add(rec.argvs.len(), std::sync::atomic::Ordering::SeqCst);
                    }
                })
            })
            .collect();
        for t in threads {
            t.join().unwrap();
        }
        assert_eq!(ran.load(std::sync::atomic::Ordering::SeqCst), 1);
        // No temporary files left behind, and the store is private.
        let names: Vec<String> = std::fs::read_dir(&d)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert!(names.iter().all(|n| !n.ends_with(".tmp")), "{names:?}");
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A symlink planted where the nonce store goes is not followed.
    #[test]
    fn the_nonce_store_does_not_follow_symlinks() {
        let d = root("link");
        let victim = d.join("victim");
        write(&victim, "keep me", 0o644);
        std::os::unix::fs::symlink(&victim, d.join("nonces.lock")).unwrap();
        assert!(NonceStore::open(d.join("nonces.json")).is_err());
        assert_eq!(std::fs::read_to_string(&victim).unwrap(), "keep me");
        let _ = std::fs::remove_dir_all(&d);
    }
}

//! tentacle-act with synthetic signed orders: what it runs, and everything
//! it refuses. Nothing here runs a real program: a recording runner stands
//! in for the system.

use std::path::Path;
use std::time::Duration;

use kora_core::wire::{Mode, ORDER_V};
use kora_core::{Order, Step};
use ring::signature::{Ed25519KeyPair, KeyPair};
use tentacle_act::allow::{self, Action};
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
    let payload = o.signed_payload().unwrap();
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
    /// What systemd calls a unit, when it has other names.
    aliases: std::collections::BTreeMap<String, Vec<String>>,
    /// systemd cannot say.
    blind: bool,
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
    fn unit_names(&mut self, unit: &str) -> Result<Vec<String>, String> {
        if self.blind {
            return Err("systemctl show failed".into());
        }
        Ok(self
            .aliases
            .get(unit)
            .cloned()
            .unwrap_or_else(|| vec![unit.to_string()]))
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
    let me = {
        use std::os::unix::fs::MetadataExt;
        std::fs::metadata(&dir).unwrap().uid()
    };
    {
        let mut n = NonceStore::open_owned(path.clone(), me).unwrap();
        let mut rec = Rec::default();
        assert!(run_with(&o, &c, &mut n, &mut rec, false).ok);
    }
    let mut n = NonceStore::open_owned(path.clone(), me).unwrap();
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
    assert!(NonceStore::open_owned(path.clone(), me).is_err());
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
fn uuids_must_be_well_formed() {
    let c = cfg("enabled");
    let long = "a".repeat(65);
    let bad = [
        "",
        "-leading-dash",
        "has space",
        "semi;colon",
        "slash/inside",
        "dot.inside",
        "../etc",
        "uuid\n",
        "caf\u{e9}-0000",
        long.as_str(),
    ];
    for b in bad {
        assert!(!allow::uuid_ok(b), "{b:?}");
        assert!(
            allow::plan(&Step::new("wait_for_device", &[b, "5m"]), &c).is_err(),
            "{b:?}"
        );
    }
    let good = "0a1b2c3d-0000-4000-8000-0123456789ab";
    assert!(allow::uuid_ok(good));
    assert!(allow::plan(&Step::new("wait_for_device", &[good, "5m"]), &c).is_ok());
    assert!(allow::uuid_ok(&"a".repeat(64)));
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
    // FT-829: no kvmd unit, by any unit verb or pause.
    for unit in [
        "kvmd.service",
        "kvmd-otg.service",
        "kvmd-nginx.service",
        "kvmd-janus.service",
        "kvmd-janus-static.service",
    ] {
        assert!(allow::unit_denied(unit), "{unit}");
        for verb in [
            "restart_unit",
            "reset_failed_unit",
            "stop_unit",
            "start_unit",
        ] {
            let o = sign(order(vec![Step::new(verb, &[unit])]), &kora_key());
            assert!(refused(&o).contains("never-touch"), "{verb} {unit}");
        }
        let o = sign(
            order(vec![Step::new("pause", &["unit", unit])]),
            &kora_key(),
        );
        assert!(refused(&o).contains("never-touch"), "pause {unit}");
    }
    // Not even the config can allow them.
    let key = |_p: &Path| Ok("ab".repeat(32));
    let base = cfg_text("enabled");
    assert!(config::parse(&base.replace("\"a.service\"", "\"sshd.service\""), key).is_err());
    // Read-only checks need no list.
    let c = cfg("enabled");
    assert!(allow::plan(&Step::new("verify", &["unit_active", "other.service"]), &c).is_ok());
}

/// FT-1443: the power targets and services are never touched, by any unit
/// verb or pause. A restart of one would reboot, halt or power off the box.
#[test]
fn power_units_are_never_touched() {
    for unit in [
        "reboot.target",
        "poweroff.target",
        "halt.target",
        "kexec.target",
        "ctrl-alt-del.target",
        "soft-reboot.target",
        "runlevel0.target",
        "runlevel6.target",
        "shutdown.target",
        "rescue.target",
        "rescue.service",
        "emergency.target",
        "emergency.service",
        "suspend.target",
        "hibernate.target",
        "hybrid-sleep.target",
        "suspend-then-hibernate.target",
        "sleep.target",
        "systemd-reboot.service",
        "systemd-poweroff.service",
        "systemd-halt.service",
        "systemd-kexec.service",
        "systemd-soft-reboot.service",
    ] {
        assert!(allow::unit_denied(unit), "{unit}");
        for verb in [
            "restart_unit",
            "reset_failed_unit",
            "stop_unit",
            "start_unit",
        ] {
            let o = sign(order(vec![Step::new(verb, &[unit])]), &kora_key());
            assert!(refused(&o).contains("never-touch"), "{verb} {unit}");
        }
        let o = sign(
            order(vec![Step::new("pause", &["unit", unit])]),
            &kora_key(),
        );
        assert!(refused(&o).contains("never-touch"), "pause {unit}");
    }
    // A look-alike that is not a power unit is still judged by the list.
    assert!(!allow::unit_denied("rebooter.service"));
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
                    let uid = me(path.parent().unwrap());
                    let mut n = NonceStore::open_owned(path, uid).unwrap();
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
        assert!(NonceStore::open_owned(d.join("nonces.json"), me(&d)).is_err());
        assert_eq!(std::fs::read_to_string(&victim).unwrap(), "keep me");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Both nonce files are checked on the open handle: wrong mode or
    /// wrong owner refuses the store (kills `check_file` returning Ok).
    #[test]
    fn the_nonce_files_must_be_private_and_owned_by_the_owner() {
        let d = root("nfiles");
        let uid = me(&d);
        let path = d.join("nonces.json");
        // A lock file with loose permissions is refused.
        write(&d.join("nonces.lock"), "", 0o644);
        let e = NonceStore::open_owned(path.clone(), uid).unwrap_err();
        assert!(e.contains("nonce lock") && e.contains("not 600"), "{e}");
        // A lock file owned by someone else is refused.
        write(&d.join("nonces.lock"), "", 0o600);
        let e = NonceStore::open_owned(path.clone(), uid.wrapping_add(1)).unwrap_err();
        assert!(e.contains("nonce lock") && e.contains("not owned"), "{e}");
        // A good lock file but a nonce file with loose permissions.
        write(&path, "{}", 0o666);
        let e = NonceStore::open_owned(path.clone(), uid).unwrap_err();
        assert!(e.contains("nonce file") && e.contains("not 600"), "{e}");
        // A nonce file owned by someone else.
        write(&path, "{}", 0o600);
        let e = NonceStore::open_owned(path.clone(), uid.wrapping_add(1)).unwrap_err();
        assert!(e.contains("not owned"), "{e}");
        // Right owner, right mode: opens.
        assert!(NonceStore::open_owned(path, uid).is_ok());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// `open` and its old name `load` really lock and load the store, as
    /// root does: files that are not root's are refused, and (when this
    /// test runs as root) a claim is kept on disk.
    #[test]
    fn open_and_load_do_the_real_checks() {
        let d = root("openload");
        let uid = me(&d);
        for (i, name) in ["open", "load"].into_iter().enumerate() {
            let path = d.join(format!("nonces-{name}.json"));
            let r = if i == 0 {
                NonceStore::open(path.clone())
            } else {
                NonceStore::load(path.clone())
            };
            if uid == 0 {
                let mut n = r.unwrap();
                assert!(n.claim("n-a", 2_000, 1_000).unwrap());
                drop(n);
                let again = NonceStore::open(path).unwrap();
                assert!(again.seen("n-a"), "{name}");
            } else {
                let e = r.unwrap_err();
                assert!(e.contains("not owned by root"), "{name}: {e}");
            }
        }
        let _ = std::fs::remove_dir_all(&d);
    }
}

#[test]
fn a_claim_keeps_earlier_nonces_and_refuses_a_repeat() {
    let mut n = NonceStore::in_memory();
    assert!(!n.seen("n-1"));
    assert!(n.claim("n-1", 5_000, 1_000).unwrap());
    assert!(n.claim("n-2", 5_000, 1_000).unwrap());
    assert!(n.claim("n-3", 6_000, 1_000).unwrap());
    // Nothing was evicted: all three are still remembered.
    for k in ["n-1", "n-2", "n-3"] {
        assert!(n.seen(k), "{k}");
    }
    assert!(!n.claim("n-2", 5_000, 1_000).unwrap());
    // Expired entries are dropped on the next claim; live ones stay.
    assert!(n.claim("n-4", 9_000, 5_500).unwrap());
    assert!(!n.seen("n-1") && !n.seen("n-2"));
    assert!(n.seen("n-3") && n.seen("n-4"));
}

#[test]
fn a_full_store_drops_only_the_oldest_expiring_nonce() {
    let mut n = NonceStore::in_memory();
    for i in 0..tentacle_act::nonce::MAX_NONCES {
        assert!(n.claim(&format!("n-{i}"), 10_000 + i as i64, 0).unwrap());
    }
    assert!(n.seen("n-0") && n.seen("n-1"));
    assert!(n.claim("n-new", 99_999, 0).unwrap());
    assert!(!n.seen("n-0"), "the oldest-expiring went");
    assert!(n.seen("n-1") && n.seen("n-new"));
    let last = format!("n-{}", tentacle_act::nonce::MAX_NONCES - 1);
    assert!(n.seen(&last));
}

// ---------- FT-815 follow-ups ----------

/// An order whose actions could run past MAX_ORDER_RUN in all is refused
/// before anything runs, so the unit's start timeout can stay short.
#[test]
fn orders_that_could_run_too_long_are_refused() {
    let wait = Step::new("wait_for_device", &["0000-TEST", "10m"]);
    let restart = Step::new("restart_unit", &["a.service"]);
    let ok = sign(order(vec![wait.clone(), restart.clone()]), &kora_key());
    let mut rec = Rec {
        exists_after: 0,
        ..Rec::default()
    };
    let mut n = NonceStore::in_memory();
    assert!(run_with(&ok, &cfg("enabled"), &mut n, &mut rec, false).ok);
    let long = sign(
        order(vec![wait.clone(), wait, restart.clone()]),
        &kora_key(),
    );
    let why = refused(&long);
    assert!(why.contains("over the 1200s limit"), "{why}");
    // Many quick steps add up too.
    let many = sign(order(vec![restart; 10]), &kora_key());
    assert!(refused(&many).contains("limit"));
    // Every action's worst case is counted.
    assert_eq!(
        Action::WaitForPath("/x".into(), allow::MAX_WAIT).budget(),
        allow::MAX_WAIT + Duration::from_secs(5)
    );
    assert!(Action::Exec(vec!["/bin/true".into()]).budget() > tentacle_act::run::EXEC_TIMEOUT);
    assert_eq!(tentacle_act::MAX_ORDER_RUN, Duration::from_secs(20 * 60));
}

/// The unit files agree with the limits in code.
#[test]
fn the_units_bound_a_run_and_its_start() {
    let svc = include_str!("../../tentacle/dist/tentacle-act@.service");
    assert!(svc.contains("\nTimeoutStartSec=25min\n"), "{svc}");
    assert!(!svc.contains("5h"));
    let sock = include_str!("../../tentacle/dist/tentacle-act.socket");
    assert!(sock.contains("\nMaxConnections=2\n"));
}

/// FT-1572: a unit with a mount namespace of its own mounts where only it can
/// see, and verifies there.
#[test]
fn the_act_unit_has_no_mount_namespace_of_its_own() {
    let svc = include_str!("../../tentacle/dist/tentacle-act@.service");
    // everything in systemd.exec that makes one
    for key in [
        "PrivateTmp",
        "PrivateDevices",
        "PrivateMounts",
        "PrivateNetwork",
        "PrivateUsers",
        "ProtectSystem",
        "ProtectHome",
        "ProtectKernelTunables",
        "ProtectKernelModules",
        "ProtectKernelLogs",
        "ProtectControlGroups",
        "ProtectClock",
        "ProtectHostname",
        "ProtectProc",
        "ProcSubset",
        "ReadOnlyPaths",
        "ReadWritePaths",
        "InaccessiblePaths",
        "ExecPaths",
        "NoExecPaths",
        "TemporaryFileSystem",
        "BindPaths",
        "BindReadOnlyPaths",
        "MountFlags",
        "MountAPIVFS",
        "MountImages",
        "ExtensionImages",
        "RootDirectory",
        "RootImage",
        "DynamicUser",
        "LogNamespace",
        "PrivateIPC",
    ] {
        assert!(
            !svc.lines().any(|l| l.starts_with(&format!("{key}="))),
            "{key} gives the unit its own mounts"
        );
    }
}

mod socket_checks {
    use super::*;
    use tentacle_act::socket;

    #[test]
    fn only_root_and_the_tentacle_user_are_served() {
        let passwd = "root:x:0:0:root:/root:/bin/sh\n\
                      tentaclex:x:998:998::/:/usr/sbin/nologin\n\
                      tentacle:x:999:999::/var/lib/tentacle:/usr/sbin/nologin\n";
        assert_eq!(socket::uid_in_passwd(passwd, "tentacle"), Some(999));
        assert_eq!(socket::uid_in_passwd(passwd, "nobody"), None);
        assert_eq!(
            socket::uid_in_passwd("tentacle:x:abc:1::/:/bin/sh", "tentacle"),
            None
        );
        assert!(socket::peer_allowed(0, Some(999)));
        assert!(socket::peer_allowed(999, Some(999)));
        assert!(!socket::peer_allowed(998, Some(999)));
        assert!(!socket::peer_allowed(1000, None));
        assert!(socket::peer_allowed(0, None));
    }

    /// A peer that connects and never finishes sending is cut off.
    #[test]
    fn a_peer_that_holds_the_connection_open_is_cut_off() {
        use std::io::Write;
        use std::os::unix::net::UnixStream;
        let (mut tx, rx) = UnixStream::pair().unwrap();
        tx.write_all(b"{\"v\":1").unwrap();
        let t = std::time::Instant::now();
        let e = socket::read_with_deadline(rx, 1024, Duration::from_millis(300)).unwrap_err();
        assert!(e.contains("did not arrive"), "{e}");
        assert!(t.elapsed() < Duration::from_secs(5));
        drop(tx);
        // A peer that sends and closes is read in full.
        let (mut tx, rx) = UnixStream::pair().unwrap();
        tx.write_all(b"order").unwrap();
        drop(tx);
        assert_eq!(
            socket::read_with_deadline(rx, 1024, socket::READ_DEADLINE).unwrap(),
            b"order"
        );
        // And never more than the cap.
        let (mut tx, rx) = UnixStream::pair().unwrap();
        tx.write_all(&[b'x'; 100]).unwrap();
        drop(tx);
        assert_eq!(
            socket::read_with_deadline(rx, 10, socket::READ_DEADLINE)
                .unwrap()
                .len(),
            10
        );
        assert_eq!(socket::READ_DEADLINE, Duration::from_secs(10));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn peer_credentials_are_read_from_the_socket() {
        use std::os::fd::AsFd;
        use std::os::unix::fs::MetadataExt;
        use std::os::unix::net::UnixStream;
        let me = std::fs::metadata("/proc/self").unwrap().uid();
        let (a, _b) = UnixStream::pair().unwrap();
        assert_eq!(socket::peer_uid(a.as_fd()).unwrap(), Some(me));
        // Not a socket: run by hand, nothing to check.
        let f = std::fs::File::open("/proc/self/status").unwrap();
        assert_eq!(socket::peer_uid(f.as_fd()).unwrap(), None);
    }

    /// The binary refuses a peer that is neither root nor the Tentacle,
    /// before it reads anything.
    #[cfg(target_os = "linux")]
    #[test]
    fn the_binary_refuses_other_peers() {
        use std::os::fd::OwnedFd;
        use std::os::unix::fs::MetadataExt;
        use std::os::unix::net::UnixStream;
        let me = std::fs::metadata("/proc/self").unwrap().uid();
        if me == 0 || socket::tentacle_uid() == Some(me) {
            return;
        }
        let (ours, theirs) = UnixStream::pair().unwrap();
        let out = std::process::Command::new(env!("CARGO_BIN_EXE_tentacle-act"))
            .stdin(std::process::Stdio::from(OwnedFd::from(theirs)))
            .output()
            .unwrap();
        drop(ours);
        assert_eq!(out.status.code(), Some(2));
        let r: ActResult = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(r.refused.as_deref(), Some("this user may not send orders"));
    }
}

#[cfg(unix)]
mod store_and_parents {
    use super::*;
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    use tentacle_act::secure;

    fn root(name: &str) -> std::path::PathBuf {
        let d = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("act815-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o755)).unwrap();
        d
    }

    fn mode(p: &std::path::Path, m: u32) {
        std::fs::set_permissions(p, std::fs::Permissions::from_mode(m)).unwrap();
    }

    /// nonces.lock and nonces.json are checked on the open handle.
    #[test]
    fn the_nonce_files_must_be_owned_and_0600() {
        let d = root("mode");
        let me = std::fs::metadata(&d).unwrap().uid();
        let path = d.join("nonces.json");
        let mut n = NonceStore::open_owned(path.clone(), me).unwrap();
        assert!(n.claim("a", NOW + 1000, NOW).unwrap());
        drop(n);
        assert!(NonceStore::open_owned(path.clone(), me).is_ok());
        // Someone else's files (as root sees a user's): refused.
        let e = NonceStore::open_owned(path.clone(), me.wrapping_add(1)).unwrap_err();
        assert!(e.contains("not owned by root"), "{e}");
        // A readable store: refused.
        mode(&path, 0o644);
        let e = NonceStore::open_owned(path.clone(), me).unwrap_err();
        assert!(e.contains("nonce file") && e.contains("644"), "{e}");
        mode(&path, 0o600);
        // A loose lock file: refused.
        let lock = d.join(tentacle_act::nonce::LOCK_FILE);
        mode(&lock, 0o666);
        let e = NonceStore::open_owned(path.clone(), me).unwrap_err();
        assert!(e.contains("nonce lock"), "{e}");
        mode(&lock, 0o600);
        // The store as a directory: refused.
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
        assert!(NonceStore::open_owned(path.clone(), me).is_err());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Temporary files a crash left behind go when the store opens.
    #[test]
    fn stale_temporary_files_are_removed_on_open() {
        let d = root("tmp");
        let me = std::fs::metadata(&d).unwrap().uid();
        for name in [".nonces.1.2.3.tmp", ".nonces.99.0.0.tmp"] {
            std::fs::write(d.join(name), b"{}").unwrap();
        }
        std::fs::write(d.join("keep.tmp"), b"x").unwrap();
        std::fs::write(d.join(".nonces.json"), b"x").unwrap();
        let _n = NonceStore::open_owned(d.join("nonces.json"), me).unwrap();
        let mut names: Vec<String> = std::fs::read_dir(&d)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert_eq!(names, vec![".nonces.json", "keep.tmp", "nonces.lock"]);
        assert!(tentacle_act::nonce::is_tmp_name(".nonces.1.tmp"));
        assert!(!tentacle_act::nonce::is_tmp_name(".nonces..tmp"));
        assert!(!tentacle_act::nonce::is_tmp_name("nonces.json"));
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A symlinked directory is resolved and every directory on its real
    /// path is checked, not just the link's target.
    #[test]
    fn symlinked_parents_are_checked_all_the_way() {
        let d = root("links");
        let me = std::fs::metadata(&d).unwrap().uid();
        let good = d.join("etc");
        std::fs::create_dir(&good).unwrap();
        mode(&good, 0o755);
        std::fs::write(good.join("f"), b"x").unwrap();
        mode(&good.join("f"), 0o644);
        // A link to a good directory, inside a good directory: fine.
        std::os::unix::fs::symlink("etc", d.join("goodlink")).unwrap();
        assert!(secure::read_checked(&d.join("goodlink/f"), me, Some(&d)).is_ok());

        // A link whose target sits under a world-writable directory: the
        // target itself is fine, but its parent is not.
        let open = d.join("open");
        std::fs::create_dir(&open).unwrap();
        let inner = open.join("inner");
        std::fs::create_dir(&inner).unwrap();
        mode(&inner, 0o755);
        std::fs::write(inner.join("f"), b"x").unwrap();
        mode(&inner.join("f"), 0o644);
        mode(&open, 0o777);
        std::os::unix::fs::symlink(&inner, d.join("badlink")).unwrap();
        let e = secure::read_checked(&d.join("badlink/f"), me, Some(&d)).unwrap_err();
        assert!(e.contains("writable"), "{e}");
        // The same file named directly is refused too.
        assert!(secure::read_checked(&inner.join("f"), me, Some(&d)).is_err());

        // A link that lives in a writable directory is not followed.
        mode(&open, 0o755);
        std::os::unix::fs::symlink(&good, open.join("hop")).unwrap();
        assert!(secure::read_checked(&open.join("hop/f"), me, Some(&d)).is_ok());
        mode(&open, 0o777);
        let e = secure::read_checked(&open.join("hop/f"), me, Some(&d)).unwrap_err();
        assert!(e.contains("writable"), "{e}");
        mode(&open, 0o755);

        // A chain of links through a bad directory is caught at the hop.
        let bad2 = d.join("bad2");
        std::fs::create_dir(&bad2).unwrap();
        std::os::unix::fs::symlink(&good, bad2.join("next")).unwrap();
        std::os::unix::fs::symlink("bad2/next", d.join("chain")).unwrap();
        assert!(secure::read_checked(&d.join("chain/f"), me, Some(&d)).is_ok());
        mode(&bad2, 0o777);
        assert!(secure::read_checked(&d.join("chain/f"), me, Some(&d)).is_err());
        mode(&bad2, 0o755);

        // A loop of links ends.
        std::os::unix::fs::symlink("loop2", d.join("loop1")).unwrap();
        std::os::unix::fs::symlink("loop1", d.join("loop2")).unwrap();
        assert!(secure::read_checked(&d.join("loop1/f"), me, Some(&d)).is_err());
        // check_dir follows the same rules.
        assert!(secure::check_dir(&d.join("goodlink"), me, Some(&d)).is_err());
        assert!(secure::check_dir(&good, me, Some(&d)).is_ok());
        let _ = std::fs::remove_dir_all(&d);
    }
}

// FT-1207: tests that kill the 8 allow.rs mutants Forge left alive.

/// allow.rs `unit_ok` (line 142): replacing the body with `true` must fail.
#[test]
fn unit_ok_rejects_malformed_names() {
    for bad in [
        "foo",
        "foo.exe",
        ".service",
        "-x.service",
        "a b.service",
        "x.service.d",
        "",
    ] {
        assert!(!allow::unit_ok(bad), "{bad:?}");
    }
    assert!(allow::unit_ok("synthetic-unit.service"));
    // `verify unit_active` takes any well-formed unit, so only unit_ok
    // stands between a malformed name and the check.
    let c = cfg("enabled");
    assert!(allow::plan(&Step::new("verify", &["unit_active", "foo"]), &c).is_err());
    assert_eq!(
        allow::plan(
            &Step::new("verify", &["unit_active", "synthetic-unit.service"]),
            &c
        )
        .unwrap(),
        Action::Verify(allow::Check::UnitActive("synthetic-unit.service".into()))
    );
}

/// allow.rs `normal_path` (line 174, three mutants): the leading-slash test
/// (`!` deleted), the `||` between the two conditions (swapped to `&&`), and
/// the length bound (`>` changed).
#[test]
fn normal_path_checks_the_slash_and_the_length() {
    // No leading slash, short: kills "delete !" and "|| -> &&".
    assert_eq!(allow::normal_path("mnt/x"), None);
    assert_eq!(allow::normal_path("x"), None);
    assert_eq!(allow::normal_path(""), None);
    assert_eq!(allow::normal_path("/mnt/x"), Some("/mnt/x".into()));
    // Exactly 256 bytes is accepted, 257 is not: kills `>` -> `>=` and
    // `>` -> `==` and `>` -> `<`.
    let at_limit = format!("/{}", "a".repeat(255));
    assert_eq!(at_limit.len(), 256);
    assert_eq!(allow::normal_path(&at_limit), Some(at_limit.clone()));
    let over = format!("/{}", "a".repeat(256));
    assert_eq!(over.len(), 257);
    assert_eq!(allow::normal_path(&over), None);
    let way_over = format!("/{}", "a".repeat(400));
    assert_eq!(allow::normal_path(&way_over), None);
}

/// allow.rs `plan`, the `apt_simulate` arm (line 329): deleting the arm
/// would send the verb to the "not on the allowlist" error.
#[test]
fn plan_builds_apt_simulate_and_time_sync() {
    let c = cfg("enabled");
    assert_eq!(
        allow::plan(&Step::new("apt_simulate", &[]), &c).unwrap(),
        Action::Exec(vec![
            "/usr/bin/apt-get".into(),
            "-s".into(),
            "upgrade".into()
        ])
    );
    assert!(allow::plan(&Step::new("apt_simulate", &["now"]), &c).is_err());
    assert_eq!(
        allow::plan(&Step::new("time_sync", &[]), &c).unwrap(),
        Action::Exec(vec![
            "/usr/bin/chronyc".into(),
            "-a".into(),
            "makestep".into()
        ])
    );
}

/// allow.rs `plan`, the `verify` arms for `mount_missing` (line 349),
/// `container_stopped` (352) and `container_healthy` (353): deleting any arm
/// would turn a valid check into "this check is not on the helper's list".
#[test]
fn plan_builds_every_verify_check() {
    let c = cfg("enabled");
    let v = |check: &str, arg: &str| allow::plan(&Step::new("verify", &[check, arg]), &c);
    assert_eq!(
        v("mount_present", "/mnt/media").unwrap(),
        Action::Verify(allow::Check::MountPresent("/mnt/media".into()))
    );
    assert_eq!(
        v("mount_missing", "/mnt/media").unwrap(),
        Action::Verify(allow::Check::MountMissing("/mnt/media".into()))
    );
    assert_eq!(
        v("container_running", "sonarr").unwrap(),
        Action::Verify(allow::Check::ContainerRunning("sonarr".into()))
    );
    assert_eq!(
        v("container_stopped", "sonarr").unwrap(),
        Action::Verify(allow::Check::ContainerStopped("sonarr".into()))
    );
    assert_eq!(
        v("container_healthy", "sonarr").unwrap(),
        Action::Verify(allow::Check::ContainerHealthy("sonarr".into()))
    );
    // The argument checks still apply to each of them.
    assert!(v("mount_missing", "/etc").is_err());
    assert!(v("container_stopped", "radarr").is_err());
    assert!(v("container_healthy", "radarr").is_err());
}

/// FT-830: a unit on the list cannot be reached by another of its names, and
/// a unit whose names cannot be read is left alone. Every step is judged
/// before the first one runs.
#[test]
fn an_alias_of_a_never_touch_unit_is_refused() {
    for (real, verb) in [
        ("ssh.service", "stop_unit"),
        ("reboot.target", "start_unit"),
        ("kvmd-otg.service", "restart_unit"),
        ("tentacle.service", "reset_failed_unit"),
    ] {
        let o = sign(
            order(vec![
                Step::new("restart_container", &["sonarr"]),
                Step::new(verb, &["fine.service"]),
            ]),
            &kora_key(),
        );
        let mut rec = Rec::default();
        rec.aliases.insert(
            "fine.service".into(),
            vec![real.to_string(), "fine.service".into()],
        );
        let mut n = NonceStore::in_memory();
        let r = run_with(&o, &cfg("enabled"), &mut n, &mut rec, false);
        assert!(r.refused.unwrap().contains("never-touch"), "{verb} {real}");
        assert!(rec.argvs.is_empty(), "{:?}", rec.argvs);
    }
    let o = sign(
        order(vec![Step::new("pause", &["unit", "fine.service"])]),
        &kora_key(),
    );
    let mut rec = Rec {
        blind: true,
        ..Rec::default()
    };
    let mut n = NonceStore::in_memory();
    let r = run_with(&o, &cfg("enabled"), &mut n, &mut rec, false);
    assert!(r.refused.unwrap().contains("cannot tell"));
    assert!(rec.argvs.is_empty());
}

#[test]
fn the_names_of_a_unit_are_asked_and_read_strictly() {
    use tentacle_act::alias;
    assert_eq!(
        alias::show_argv("a.service"),
        [
            "/usr/bin/systemctl",
            "--no-ask-password",
            "show",
            "--property=Id",
            "--property=Names",
            "--",
            "a.service"
        ]
    );
    let names = alias::parse_names("Id=ssh.service\nNames=ssh.service other.service\n").unwrap();
    assert!(alias::check("other.service", Ok(names)).is_err());
    let names = alias::parse_names("Names=a.service\nId=a.service\n").unwrap();
    assert!(alias::check("a.service", Ok(names)).is_ok());
    for text in ["", "Id=a.service\n", "Names=a.service\n", "Id=\nNames=\n"] {
        assert!(alias::parse_names(text).is_none(), "{text:?}");
    }
    assert!(alias::check("a.service", Ok(Vec::new())).is_err());
}

/// FT-830: not one of them is run for anybody.
#[test]
fn the_pikvm_unsafe_verbs_are_refused() {
    for verb in kora_core::allow::PIKVM_UNSAFE_VERBS {
        assert!(!allow::VERBS.contains(verb), "{verb}");
        let o = sign(order(vec![Step::new(*verb, &[])]), &kora_key());
        assert!(refused(&o).contains("PiKVM"), "{verb}");
    }
}

/// FT-1371: every playbook's fix is one the helper accepts, or it is record
/// only. The order goes through the whole of `handle`, so the time limit of
/// one order counts too.
#[test]
fn every_playbook_remedy_is_accepted_by_the_helper_or_record_only() {
    use kora_core::Event;
    use kora_core::wire::{Severity, Source};

    let planner = kora_core::Planner::starter().unwrap();
    let event = Event::new(DEVICE, Source::App, NOW, Severity::Error, "synthetic")
        .with_unit("fine.service")
        .with_container("sonarr")
        .with_field("mount", "/mnt/media")
        .with_field("uuid", "0000-TEST");
    let text = cfg_text("enabled").replace(
        "containers = [\"sonarr\", \"qbittorrent\"]",
        "containers = [\"sonarr\", \"radarr\", \"bazarr\", \"qbittorrent\"]",
    );
    let pk = hex::encode(kora_key().public_key().as_ref());
    let c = config::parse(&text, |_p: &Path| Ok(pk.clone())).unwrap();
    let mut runs = Vec::new();
    for pb in planner.playbooks() {
        let mut steps = Vec::new();
        for t in pb.pause.iter().chain(&pb.remedy) {
            if t.verb == "run_maintenance" {
                let flow = planner.flow(&t.args[0]).expect("the flow");
                steps.extend(flow.expand(&Default::default()).steps);
                continue;
            }
            let (step, problems) = t.render(&event);
            assert!(problems.is_empty(), "{}: {problems:?}", pb.id);
            steps.push(step);
        }
        if steps.iter().all(|s| s.verb == "record") {
            continue;
        }
        let o = sign(order(steps), &kora_key());
        let mut rec = Rec::default();
        let mut n = NonceStore::in_memory();
        let r = run_with(&o, &c, &mut n, &mut rec, true);
        assert!(r.refused.is_none(), "{}: {:?}", pb.id, r.refused);
        runs.push(pb.id.as_str());
    }
    runs.sort_unstable();
    assert_eq!(
        runs,
        [
            "container_died",
            "container_unhealthy",
            "mount_missing",
            "unit_failed",
            "vpn_down_qbittorrent",
        ]
    );
}

/// FT-1371: the planner's list of checks and the helper's arms are the same:
/// every listed check builds, and the helper refuses any other before them.
#[test]
fn every_listed_check_is_one_the_helper_runs() {
    let c = cfg("enabled");
    for check in kora_core::allow::HELPER_CHECKS {
        let target = if check.starts_with("mount") {
            "/mnt/media"
        } else if check.starts_with("unit") {
            "a.service"
        } else {
            "sonarr"
        };
        let step = Step::new("verify", &[*check, target]);
        let got = allow::plan(&step, &c);
        assert!(matches!(got, Ok(Action::Verify(_))), "{check}: {got:?}");
    }
    assert!(allow::plan(&Step::new("verify", &["http_ok", "a.service"]), &c).is_err());
}

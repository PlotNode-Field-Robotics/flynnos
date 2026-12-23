//! A mount sent through the real socket, checked from the machine's own mount
//! table (FT-1572). It installs the shipped units on this machine, so it runs
//! only as root on a throwaway one (CI's `act-vm` job), and never by itself.

#![cfg(target_os = "linux")]

use std::io::{Read, Write};
use std::net::Shutdown;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::Command;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use kora_core::wire::{Mode, ORDER_V};
use kora_core::{Order, Step};
use ring::rand::{SecureRandom, SystemRandom};
use ring::signature::{Ed25519KeyPair, KeyPair};
use tentacle_act::{ActResult, hex};

const MNT: &str = "/mnt/tentacle-act-vm";
const SOCK: &str = "/run/tentacle-act.sock";
const UNITS: &str = "/etc/systemd/system";

fn sh(argv: &[&str]) {
    let ok = Command::new(argv[0])
        .args(&argv[1..])
        .status()
        .unwrap_or_else(|e| panic!("{argv:?}: {e}"))
        .success();
    assert!(ok, "{argv:?}");
}

fn put(path: &str, mode: u32, text: &[u8]) {
    std::fs::create_dir_all(Path::new(path).parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
}

/// Is `MNT` mounted on the machine, as PID 1 sees it?
fn on_the_host() -> bool {
    std::fs::read_to_string("/proc/1/mountinfo")
        .unwrap()
        .lines()
        .any(|l| l.split(' ').nth(4) == Some(MNT))
}

/// Sign an order with these steps and send it through the socket.
fn send(key: &Ed25519KeyPair, nonce: &str, steps: &[(&str, &[&str])]) -> ActResult {
    let now = i64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis(),
    )
    .unwrap();
    let mut o = Order {
        v: ORDER_V,
        id: format!("ord-{nonce}"),
        device: "DV-0".into(),
        issued_ms: now - 1000,
        expires_ms: now + 60_000,
        playbook: "mount_missing".into(),
        would_have: Some("wh-1".into()),
        mode: Mode::Enforce,
        actions: steps
            .iter()
            .map(|(verb, args)| Step {
                verb: (*verb).to_string(),
                args: args.iter().map(|a| (*a).to_string()).collect(),
            })
            .collect(),
        nonce: nonce.into(),
        signature: Vec::new(),
    };
    o.signature = key.sign(&o.signed_payload().unwrap()).as_ref().to_vec();
    let mut s = UnixStream::connect(SOCK).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(60))).unwrap();
    s.write_all(&serde_json::to_vec(&o).unwrap()).unwrap();
    s.shutdown(Shutdown::Write).unwrap();
    let mut out = String::new();
    s.read_to_string(&mut out).unwrap();
    serde_json::from_str(&out).unwrap_or_else(|e| panic!("{e}: {out:?}"))
}

#[test]
#[ignore = "installs units on this machine: CI's act-vm job runs it"]
fn a_mount_through_the_socket_is_on_the_machine() {
    assert_eq!(
        std::env::var("TENTACLE_ACT_VM").as_deref(),
        Ok("1"),
        "set TENTACLE_ACT_VM=1, on a machine to throw away"
    );
    assert!(
        !Path::new("/etc/tentacle").exists(),
        "a Tentacle is installed here: not touching it"
    );
    // the program and the units, as shipped
    let dist = Path::new(env!("CARGO_MANIFEST_DIR")).join("../tentacle/dist");
    let program = std::fs::read(env!("CARGO_BIN_EXE_tentacle-act")).unwrap();
    put("/usr/libexec/tentacle-act", 0o755, &program);
    for unit in ["tentacle-act@.service", "tentacle-act.socket"] {
        put(
            &format!("{UNITS}/{unit}"),
            0o644,
            &std::fs::read(dist.join(unit)).unwrap(),
        );
    }
    if !Command::new("id")
        .arg("tentacle")
        .status()
        .unwrap()
        .success()
    {
        sh(&["useradd", "--system", "--user-group", "tentacle"]);
    }
    // a throwaway key made here, and a synthetic tmpfs to mount
    let mut seed = [0u8; 32];
    SystemRandom::new().fill(&mut seed).unwrap();
    let key = Ed25519KeyPair::from_seed_unchecked(&seed).unwrap();
    put(
        "/etc/tentacle/kora.pub",
        0o644,
        hex::encode(key.public_key().as_ref()).as_bytes(),
    );
    put(
        "/etc/tentacle/tentacle.toml",
        0o644,
        format!(
            "device = \"DV-0\"\nact = \"enabled\"\n\n[kora]\npublic_key_file = \"/etc/tentacle/kora.pub\"\n\n[act_helper]\nmounts = [\"{MNT}\"]\nunits = [\"actvm-web.service\", \"actvm-plain.service\"]\n"
        )
        .as_bytes(),
    );
    std::fs::create_dir_all(MNT).unwrap();
    let mut fstab = std::fs::OpenOptions::new()
        .append(true)
        .open("/etc/fstab")
        .unwrap();
    writeln!(fstab, "\nactvm {MNT} tmpfs noauto,size=1m 0 0").unwrap();
    drop(fstab);
    sh(&["systemctl", "daemon-reload"]);
    sh(&["systemctl", "start", "tentacle-act.socket"]);
    assert!(!on_the_host());

    let mount: [(&str, &[&str]); 2] = [("mount", &[MNT]), ("verify", &["mount_present", MNT])];
    let r = send(&key, "n-1", &mount);
    assert!(r.ok, "{r:?}");
    assert!(
        on_the_host(),
        "act says mounted, the machine says not: {r:?}"
    );
    println!("act-vm: mounted through the shipped units, and seen in /proc/1/mountinfo");

    // there is no unmount verb: the machine unmounts, and act must see it
    sh(&["umount", MNT]);
    let r = send(&key, "n-2", &[("verify", &["mount_missing", MNT])]);
    assert!(r.ok && !on_the_host(), "{r:?}");
    let r = send(&key, "n-3", &[("verify", &["mount_present", MNT])]);
    assert!(!r.ok, "{r:?}");
    println!("act-vm: unmounted on the machine, and verify answers missing");

    // FT-830: the alias check against a real systemd. One unit has a
    // never-touch name and is also known by a harmless one; one is ordinary.
    for (name, alias) in [
        ("kvmd-actvm.service", "Alias=actvm-web.service\n"),
        ("actvm-plain.service", ""),
    ] {
        put(
            &format!("{UNITS}/{name}"),
            0o644,
            format!(
                "[Service]\nType=oneshot\nRemainAfterExit=yes\nExecStart=/bin/true\n\n[Install]\nWantedBy=multi-user.target\n{alias}"
            )
            .as_bytes(),
        );
    }
    sh(&["systemctl", "daemon-reload"]);
    sh(&[
        "systemctl",
        "enable",
        "kvmd-actvm.service",
        "actvm-plain.service",
    ]);
    let r = send(&key, "n-a1", &[("restart_unit", &["actvm-web.service"])]);
    let why = r.refused.clone().unwrap_or_default();
    assert!(
        why.contains("also kvmd-actvm.service, on the never-touch list"),
        "{r:?}"
    );
    let r = send(&key, "n-a2", &[("restart_unit", &["actvm-plain.service"])]);
    assert!(r.ok && r.refused.is_none(), "{r:?}");
    println!("act-vm: an alias of a never-touch unit is refused, an ordinary unit restarted");

    // the old setting: a mount namespace of its own, which the check must
    // not be fooled by
    put(
        &format!("{UNITS}/tentacle-act@.service.d/old.conf"),
        0o644,
        b"[Service]\nPrivateTmp=yes\nProtectHome=yes\n",
    );
    sh(&["systemctl", "daemon-reload"]);
    let r = send(&key, "n-4", &mount);
    assert!(r.steps[0].ok, "mount itself succeeds in there: {r:?}");
    assert!(!on_the_host(), "the old setting reached the machine");
    assert!(!r.ok, "verify was fooled: {r:?}");
    println!("act-vm: with PrivateTmp and ProtectHome the mount never reaches the machine");
}

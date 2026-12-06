//! The ssh command line is valid for the real `ssh`: `ssh -G` prints the
//! configuration it would use and connects to nothing.

use flynnos_devices::ca::{Cert, Kind};
use flynnos_devices::ssh::{SshTarget, control_path, ssh_args};
use std::path::Path;
use std::process::Command;

#[test]
fn the_real_ssh_reads_every_option_and_resolves_the_config_we_mean() {
    if flynnos_devices::ca::tool_path("ssh").is_err() {
        assert!(std::env::var_os("CI").is_none(), "ssh is missing in CI");
        eprintln!("ssh not installed: skipped");
        return;
    }
    // ssh drops an identity file that does not exist: make two empty ones
    let dir = std::env::temp_dir().join(format!("flynnos-ssh-g-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let key = dir.join("s4");
    std::fs::write(&key, "").unwrap();
    let cert = Cert {
        device: "nuc".into(),
        kind: Kind::Ops,
        principal: "nuc-ops".into(),
        key_id: "k".into(),
        serial: 4,
        key_path: key.clone(),
        cert_path: dir.join("s4-cert.pub"),
        issued_ms: 0,
        expires_ms: 90_000,
    };
    let t = SshTarget {
        host: "nuc.example".into(),
        port: 2222,
        user: "flynnos".into(),
        known_hosts: "/data/known_hosts".into(),
        control_dir: "/data/run".into(),
    };
    let mut args = ssh_args(&t, &cert, 0, &["disk.usage".into()]);
    args.insert(0, "-G".into());
    let o = Command::new("ssh").args(&args).output().unwrap();
    assert!(
        o.status.success(),
        "ssh -G refused our options: {}",
        String::from_utf8_lossy(&o.stderr)
    );
    let out = String::from_utf8_lossy(&o.stdout).to_lowercase();
    let has = |line: &str| out.lines().any(|l| l == line);
    assert!(has("port 2222"), "{out}");
    assert!(has("user flynnos"), "{out}");
    assert!(has("hostname nuc.example"), "{out}");
    assert!(
        has("controlmaster auto") || has("controlmaster true"),
        "{out}"
    );
    assert!(has("controlpersist 90"), "{out}");
    assert!(
        has(&format!("certificatefile {}", dir.join("s4-cert.pub").display()).to_lowercase()),
        "{out}"
    );
    // our key is the only identity: no default key of the user is offered
    let ids: Vec<&str> = out
        .lines()
        .filter(|l| l.starts_with("identityfile "))
        .collect();
    assert_eq!(
        ids,
        vec![
            format!("identityfile {}", key.display())
                .to_lowercase()
                .as_str()
        ],
        "{out}"
    );
    assert!(has("userknownhostsfile /data/known_hosts"), "{out}");
    let cp = format!(
        "controlpath {}",
        control_path(Path::new("/data/run"), "nuc", "nuc-ops", 4).display()
    );
    assert!(has(&cp), "{out}");
    assert!(
        has("forwardagent no") && has("clearallforwardings yes"),
        "{out}"
    );
    assert!(has("identitiesonly yes"), "{out}");
    let _ = std::fs::remove_dir_all(&dir);
}

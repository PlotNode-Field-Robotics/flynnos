//! Unit and container names (FT-1378). Synthetic data only.

use kora_core::names::clean_name;
use kora_core::wire::MAX_ID;

fn tag(name: &str) -> String {
    format!("{:08x}", kora_core::hash::fnv64(&[name]) & 0xffff_ffff)
}

#[test]
fn ordinary_names_stay_as_they_are() {
    let id = "0123456789abcdef".repeat(4);
    for name in [
        "nginx.service",
        "getty@tty1.service",
        "user@1000.service",
        "wg-quick@wg0.service",
        "openvpn@client.work.service",
        "systemd-fsck@dev-disk-by\\x2duuid-0a1b2c3d\\x2d4e5f.service",
        "NetworkManager-wait-online.service",
        "systemd-ask-password-console.path",
        "session-c2.scope",
        "mnt-media.mount",
        "certbot.timer",
        "com.apple.mdworker.shared.01000000-0300-0000-0000-000000000000",
        "addon_core_mosquitto",
        "app_2af0a32d_batmon",
        "proj-web-1",
        "peaceful_einstein",
        &format!("docker-{id}.scope"),
        "run-r0123456789abcdef0123456789abcdef.service",
    ] {
        assert_eq!(clean_name(name, tag), None, "{name}");
    }
}

#[test]
fn a_private_name_is_cleaned_and_stays_apart() {
    let names = [
        "sync@bob@example.com.service",
        "sync@amy@example.com.service",
    ];
    let out: Vec<String> = names
        .iter()
        .map(|n| clean_name(n, tag).expect("changed"))
        .collect();
    for (name, o) in names.iter().zip(&out) {
        assert!(!o.contains("example.com"), "{o}");
        assert!(
            o.starts_with("sync@<email>~") && o.ends_with(".service"),
            "{o}"
        );
        // the same every time, and left alone when it arrives again
        assert_eq!(clean_name(name, tag).as_ref(), Some(o));
        assert_eq!(clean_name(o, tag), None, "{o}");
    }
    assert_ne!(out[0], out[1]);
}

#[test]
fn a_secret_in_a_name_goes() {
    let key = ["AKIA", "ABCDEFGHIJKLMNOP"].concat();
    for name in [
        format!("job-{key}"),
        format!("backup@{key}.service"),
        format!("api_token={key}.service"),
    ] {
        let out = clean_name(&name, tag).expect("changed");
        assert!(!out.contains(&key), "{out}");
        assert_eq!(clean_name(&out, tag), None, "{out}");
    }
    let long = format!("{}-bob@example.com", "a-".repeat(200));
    assert!(clean_name(&long, tag).expect("changed").len() <= MAX_ID);
}

/// A tag alone does not pass a name through.
#[test]
fn a_look_alike_of_a_cleaned_name_is_still_scrubbed() {
    let out = clean_name("<x>-bob@example.com~0badc0de", tag).expect("changed");
    assert!(!out.contains("bob@"), "{out}");
}

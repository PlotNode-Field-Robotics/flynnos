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

/// Names a machine made up stay, whatever their digits look like.
#[test]
fn machine_made_names_stay() {
    let id = "0123456789abcdef".repeat(4);
    let uuid = "0a1b2c3d-4e5f-6789-abcd-ef0123456789";
    let slice = uuid.replace('-', "_");
    let mount = uuid.replace('-', "\\x2d");
    for name in [
        // containers and compose
        id.clone(),
        "proj_web_1".into(),
        "stack-redis-2".into(),
        format!("docker-{id}.scope"),
        format!("libpod-{id}.scope"),
        format!("libpod-conmon-{id}.scope"),
        format!("crio-{id}.scope"),
        format!("cri-containerd-{id}.scope"),
        // Kubernetes
        format!("k8s_coredns_coredns-7db6d8ff4d-x2k9p_kube-system_{uuid}_0"),
        format!("k8s_POD_web-0_default_{uuid}_1"),
        format!("kubepods-besteffort-pod{slice}.slice"),
        // Home Assistant
        "app_1a2b3c4d_name".into(),
        "addon_1a2b3c4d_zigbee2mqtt".into(),
        "hassio_supervisor".into(),
        "homeassistant".into(),
        // mounts, swaps and devices
        format!("var-lib-docker-overlay2-{id}-merged.mount"),
        format!("var-lib-docker-containers-{id}-mounts-shm.mount"),
        "run-docker-netns-0a1b2c3d4e5f.mount".into(),
        "run-user-1000.mount".into(),
        "boot-efi.mount".into(),
        "snap-core22-1380.mount".into(),
        "proc-sys-fs-binfmt_misc.automount".into(),
        format!("dev-disk-by\\x2duuid-{mount}.device"),
        "dev-mapper-fedora\\x2droot.swap".into(),
        "sys-subsystem-net-devices-eth0.device".into(),
        "dev-ttyS0.device".into(),
        "swapfile.swap".into(),
        // transient and templates
        "run-p1234-i5678.scope".into(),
        "run-u42.service".into(),
        "run-r0123456789abcdef0123456789abcdef.scope".into(),
        "session-12.scope".into(),
        "container-getty@1.service".into(),
        "serial-getty@ttyS0.service".into(),
        "modprobe@efi_pstore.service".into(),
        // launchd labels
        "com.apple.Safari".into(),
        "com.apple.metadata.mds".into(),
        "homebrew.mxcl.postgresql@16".into(),
        "org.nix-community.home.agent".into(),
    ] {
        assert_eq!(clean_name(&name, tag), None, "{name}");
    }
}

/// systemd's escapes hide nothing.
#[test]
fn an_escaped_private_name_is_cleaned() {
    let name = "sync@bob\\x40example.com.service";
    let out = clean_name(name, tag).expect("changed");
    assert!(
        out.starts_with("sync@<email>~") && out.ends_with(".service"),
        "{out}"
    );
    assert!(!out.contains("bob"), "{out}");
    let mount = clean_name("mnt-bob\\x40example.com.mount", tag).expect("changed");
    assert!(!mount.contains("bob"), "{mount}");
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

/// Ordinary escaped mount, device and scope names, and display connectors.
#[test]
fn escaped_names_of_ordinary_things_stay() {
    for name in [
        "sys-devices-platform-gpu-drm-card1-card1\\x2dHDMI\\x2dA\\x2d1.device",
        "sys-devices-platform-gpu-drm-card0-card0\\x2deDP\\x2d1.device",
        "sys-devices-pci0000:00-0000:00:02.0-drm-card1-card1\\x2dDP\\x2d2.device",
        "system-systemd\\x2dcryptsetup.slice",
        "system-systemd\\x2dfsck.slice",
        "systemd-cryptsetup@luks\\x2d0a1b2c3d\\x2d4e5f\\x2d6789\\x2dabcd\\x2def0123456789.service",
        "app-gnome-gnome\\x2dkeyring\\x2dpkcs11-2250.scope",
        "dev-disk-by\\x2dlabel-FEDORA.device",
        "dev-disk-by\\x2dpartlabel-EFI\\x20System\\x20Partition.device",
        "run-media-user-My\\x20Disk.mount",
        "mnt-media\\x2dpool.mount",
    ] {
        assert_eq!(clean_name(name, tag), None, "{name}");
    }
}

/// An escaped part is judged whole too: a key with its dashes written out.
#[test]
fn a_key_with_literal_dashes_in_an_escaped_name_goes() {
    let key = ["xoxb", "-123456789012-", "AbCdEfGhIjKlMnOpQrStUvWx"].concat();
    for name in [
        format!("job\\x20{key}.service"),
        format!("mnt\\x20{key}.mount"),
    ] {
        let out = clean_name(&name, tag).expect("changed");
        assert!(!out.contains("AbCdEf"), "{name} -> {out}");
    }
}

/// A name too long, or in too many pieces, is hidden unread.
#[test]
fn a_name_that_is_no_name_is_hidden_whole() {
    for name in [
        format!("{}a@x.mount", "a-".repeat(5000)),
        format!("{}a.mount", "a-".repeat(60)),
        "y".repeat(MAX_ID + 1),
    ] {
        let out = clean_name(&name, tag).expect("changed");
        assert!(out.starts_with("<name>~"), "{out}");
        assert_eq!(clean_name(&out, tag), None, "{out}");
    }
}

/// A template unit for a path (fsck of a disk) keeps its name: a label or a
/// disk id that only looks random is no secret.
#[test]
fn units_for_a_disk_path_stay() {
    let mut names = Vec::new();
    for path in [
        "dev-disk-by\\x2dlabel-QZRVK",
        "dev-disk-by\\x2dlabel-QZTWM",
        "dev-disk-by\\x2duuid-A7C4\\x2dE2F9",
        "dev-disk-by\\x2did-ata\\x2dMADEUP_SSD_870_EVO_1TB_S0X0NX0R000000A",
        "dev-disk-by\\x2did-nvme\\x2dMadeUp_SSD_980_PRO_1TB_S0X0NX0R000000B\\x2dpart1",
    ] {
        names.push(format!("systemd-fsck@{path}.service"));
        names.push(format!("blockdev@{path}.target"));
        names.push(format!("systemd-growfs@{path}.service"));
    }
    for name in names {
        assert_eq!(clean_name(&name, tag), None, "{name}");
    }
}

#[test]
fn a_known_key_in_a_disk_path_goes() {
    let slack = ["xoxb", "-123456789012-", "AbCdEfGhIjKlMnOpQrStUvWx"].concat();
    let github = ["ghp_", "AbCdEfGhIjKlMnOpQrStUvWxYz0123456789"].concat();
    for name in [
        format!("systemd-fsck@dev-{slack}.service"),
        format!("blockdev@dev-disk-by\\x2dlabel-{slack}.target"),
        format!("systemd-fsck@dev-disk-by\\x2dlabel-{github}.service"),
    ] {
        let out = clean_name(&name, tag).expect("changed");
        assert!(!out.contains("AbCdEf"), "{name} -> {out}");
    }
}

/// The lenient rule for a disk path is for the templates made for one.
#[test]
fn only_disk_templates_keep_a_random_looking_path() {
    let path = "dev-disk-by\\x2dlabel-QZRVK7fKw9pLm3Xz8R";
    for template in ["systemd-fsck", "blockdev", "mdmon"] {
        let name = format!("{template}@{path}.service");
        assert_eq!(clean_name(&name, tag), None, "{name}");
    }
    let name = format!("sync@{path}.service");
    assert!(clean_name(&name, tag).is_some(), "{name}");
}

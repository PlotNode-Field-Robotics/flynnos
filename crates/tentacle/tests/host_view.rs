//! What the Tentacle sees of the machine it runs on (FT-1574, FT-1580) and
//! how it is put there (FT-1575, FT-1572 in `tentacle-act`, FT-1582).

use std::path::{Path, PathBuf};
use std::time::Duration;

use kora_core::{Event, Severity};
use tentacle::collectors::Poll;
use tentacle::collectors::metrics::{Metrics, arc_reclaimable_kb};
use tentacle::conditions::{Conditions, DiskSample};
use tentacle::probe::{Facts, ProbeCfg, Prober};
use tentacle::sys::FsStat;

const T0: i64 = 1_800_000_000_000;
const MIN5: i64 = 5 * 60 * 1000;

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("tentacle-host-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn put(root: &Path, rel: &str, text: &str) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

fn script(p: &Path, body: &str) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755)).unwrap();
}

fn prober(root: &Path) -> Prober {
    Prober::new(
        ProbeCfg {
            systemctl: "systemctl".into(),
            docker_socket: root.join("docker.sock"),
            root: root.to_path_buf(),
            proc_root: root.join("proc"),
            sys_root: root.join("sys"),
        },
        Facts::default(),
    )
}

#[test]
fn mount_checks_read_the_hosts_table_and_the_file_systems_own_options() {
    let d = tmp("mounts");
    // every mount is `ro` to the sandbox; the superblock says what is true
    let host = "22 1 8:1 / / ro,relatime - ext4 /dev/sdX1 rw\n\
                23 22 8:2 / /mnt/dead rw,relatime - ext4 /dev/sdY1 ro,errors=remount-ro\n";
    put(&d, "proc/1/mountinfo", host);
    put(
        &d,
        "proc/self/mountinfo",
        &format!("{host}24 22 0:99 / /root rw - tmpfs tmpfs rw\n"),
    );
    let p = prober(&d);
    assert_eq!(p.answer("mount_readonly:/", T0), Some(false));
    assert_eq!(p.answer("mount_writable:/", T0), Some(true));
    assert_eq!(p.answer("mount_readonly:/mnt/dead", T0), Some(true));
    // the sandbox's own cover is not a mount of the machine's
    assert_eq!(p.answer("mount_present:/root", T0), Some(false));
    // and `df` would answer for the cover, so it is not asked
    assert_eq!(p.answer("disk_used_above:/root:0", T0), None);
}

#[test]
fn a_zfs_disk_check_is_answered_by_its_pool() {
    let d = tmp("probe-zfs");
    let table = "40 1 0:50 / /tank rw - zfs tank rw\n";
    put(&d, "proc/self/mountinfo", table);
    script(&d.join("zpool"), "printf 'tank\\t1000\\t950\\t50\\n'");
    let p = prober(&d).with_zpool(d.join("zpool").to_str().unwrap());
    assert_eq!(p.answer("disk_used_above:/tank:90", T0), Some(true));
    assert_eq!(p.answer("disk_used_above:/tank:96", T0), Some(false));
}

fn looks_empty(_: &Path) -> Result<FsStat, String> {
    Ok(FsStat {
        total: 1000,
        avail: 990,
        free: 990,
        inodes_free: 10,
    })
}

const ZFS: &str = "40 1 0:50 / /tank rw - zfs tank rw\n\
                   41 1 0:51 / /tank/media rw - zfs tank/media rw\n";

fn metrics(d: &Path, zpool: impl FnMut() -> Result<String, String> + Send + 'static) -> Metrics {
    Metrics::new(
        d.join("proc"),
        d.join("sys"),
        Duration::from_secs(60),
        Duration::from_secs(300),
        85.0,
    )
    .with_statvfs(looks_empty)
    .with_zpool(zpool)
}

fn round(m: &mut Metrics, n: i64) -> (Vec<Event>, Vec<Event>) {
    let mut out = Vec::new();
    m.poll("DV-0", T0 + n * MIN5, &mut out).unwrap();
    let disks = out
        .iter()
        .filter(|e| e.fields.get("sample").map(String::as_str) == Some("disk"))
        .cloned()
        .collect();
    let notes = out
        .into_iter()
        .filter(|e| e.severity == Severity::Notice)
        .collect();
    (disks, notes)
}

fn field<'a>(e: &'a Event, k: &str) -> &'a str {
    e.fields.get(k).map_or("", String::as_str)
}

#[test]
fn two_datasets_of_one_pool_give_one_sample_at_the_pools_fill() {
    let d = tmp("zfs");
    put(&d, "proc/self/mountinfo", ZFS);
    let mut m = metrics(&d, || Ok("tank\t1000\t950\t50\n".into()));
    let (disks, notes) = round(&mut m, 0);
    assert_eq!(disks.len(), 1, "{disks:?}");
    assert_eq!(field(&disks[0], "mount"), "/tank");
    assert_eq!(field(&disks[0], "used_pct"), "95");
    assert_eq!(field(&disks[0], "free_bytes"), "50");
    assert_eq!(field(&disks[0], "zfs"), "pool");
    assert!(notes.is_empty());

    // the pool's own dataset not mounted: the shortest mount point stands
    put(
        &d,
        "proc/self/mountinfo",
        "41 1 0:51 / /srv/media rw - zfs tank/media rw\n\
         42 1 0:52 / /data rw - zfs tank/data rw\n",
    );
    let (disks, _) = round(&mut m, 1);
    assert_eq!(disks.len(), 1);
    assert_eq!(field(&disks[0], "mount"), "/data");
}

#[test]
fn without_zpool_the_figures_are_per_dataset_and_it_is_said_once() {
    let d = tmp("zfs-none");
    put(&d, "proc/self/mountinfo", ZFS);
    let mut m = metrics(&d, || Err("zpool: cannot start: entity not found".into()));
    for n in 0..3 {
        let (disks, notes) = round(&mut m, n);
        assert_eq!(disks.len(), 2);
        assert!(disks.iter().all(|e| field(e, "zfs") == "per_dataset"));
        assert_eq!(notes.len(), usize::from(n == 0), "{notes:?}");
    }
}

#[test]
fn a_moments_trouble_with_zpool_sends_no_dataset_figures() {
    let d = tmp("zfs-blip");
    put(&d, "proc/self/mountinfo", ZFS);
    let mut calls = 0;
    let mut m = metrics(&d, move || {
        calls += 1;
        if calls == 1 {
            Ok("tank\t1000\t950\t50\n".into())
        } else {
            Err("timed out".into())
        }
    });
    assert_eq!(round(&mut m, 0).0.len(), 1);
    for n in 1..6 {
        assert!(round(&mut m, n).0.is_empty(), "round {n}");
    }
    let (disks, notes) = round(&mut m, 6);
    assert_eq!((disks.len(), notes.len()), (2, 1));
}

#[test]
fn per_dataset_figures_never_close_a_full_pool() {
    let mut c = Conditions::default();
    let mut feed = |n: i64, pct: f64, partial: bool| {
        let mut out = Vec::new();
        c.disk(
            "DV-0",
            T0 + n * MIN5,
            DiskSample {
                mount: "/tank",
                key: "/tank",
                used_pct: pct,
                read_only: false,
                partial,
            },
            90.0,
            &mut out,
        );
        out.len()
    };
    assert_eq!(feed(0, 95.0, false) + feed(1, 95.0, false), 1);
    assert_eq!(
        feed(2, 1.0, true) + feed(3, 1.0, true) + feed(4, 1.0, true),
        0
    );
    assert_eq!(feed(5, 40.0, false) + feed(6, 40.0, false), 1, "cleared");
}

#[test]
fn the_zfs_cache_counts_as_available_memory() {
    let stats = "13 1 0x01 123 33456 1 2\nname type data\n\
                 c_min 4 102400\nc_max 4 999999999\nsize 4 409600\n";
    assert_eq!(arc_reclaimable_kb(stats), 300);
    assert_eq!(arc_reclaimable_kb(""), 0);
    let d = tmp("arc");
    put(
        &d,
        "proc/meminfo",
        "MemTotal: 1000 kB\nMemAvailable: 100 kB\n",
    );
    put(&d, "proc/spl/kstat/zfs/arcstats", stats);
    let e = metrics(&d, || Err(String::new())).system_sample("DV-0", T0);
    assert_eq!(field(&e, "mem_available_kb"), "400");
    assert_eq!(field(&e, "mem_used_pct"), "60");
    assert_eq!(prober(&d).answer("memory_used_above:70", T0), Some(false));
}

#[test]
fn the_service_measures_home_instead_of_its_cover() {
    let unit = include_str!("../dist/tentacle.service");
    for line in [
        "ProtectHome=read-only",
        "InaccessiblePaths=-/root -/run/user",
        "ProtectSystem=strict",
    ] {
        assert!(unit.lines().any(|l| l == line), "{line}");
    }
    let nix = include_str!("../dist/nixos/tentacle.nix");
    for line in [
        "ProtectHome = \"read-only\";",
        "InaccessiblePaths = [ \"-/root\" \"-/run/user\" ];",
        "\"/run/current-system/sw\"",
    ] {
        assert!(nix.contains(line), "{line}");
    }
}

#[test]
fn the_app_image_is_built_with_the_workspaces_rust() {
    let toolchain = include_str!("../../../rust-toolchain.toml");
    let channel = toolchain
        .lines()
        .find_map(|l| l.strip_prefix("channel = \""))
        .and_then(|l| l.strip_suffix('"'))
        .unwrap();
    let minor = channel.rsplit_once('.').unwrap().0;
    let docker = include_str!("../../../addons/tentacle/Dockerfile");
    assert!(
        docker.contains(&format!("library/rust:{minor}-alpine@sha256:")),
        "the Dockerfile's Rust is not {minor}"
    );
}

/// Run `install.sh` for real, as an ordinary user, with its fixed paths
/// pointed into a folder and root's commands stood in for.
#[cfg(target_os = "linux")]
mod installer {
    use super::*;
    use std::os::unix::fs::MetadataExt;
    use std::process::Command;

    const V: &str = "9.9.9";

    struct Device {
        d: PathBuf,
    }

    impl Device {
        fn new(name: &str) -> Device {
            let d = tmp(name);
            let dist = Path::new(env!("CARGO_MANIFEST_DIR")).join("dist");
            for f in [
                "tentacle.service",
                "tentacle.example.toml",
                "tentacle-act@.service",
                "tentacle-act.socket",
            ] {
                put(
                    &d,
                    &format!("dist/{f}"),
                    &std::fs::read_to_string(dist.join(f)).unwrap(),
                );
            }
            let mut s = std::fs::read_to_string(dist.join("install.sh")).unwrap();
            let root = d.join("root").to_string_lossy().into_owned();
            for (from, to) in [
                ("PREFIX=/usr/local/bin", format!("PREFIX={root}/bin")),
                ("ETC=/etc/tentacle", format!("ETC={root}/etc")),
                (
                    "UNIT_DIR=/etc/systemd/system",
                    format!("UNIT_DIR={root}/units"),
                ),
                (
                    "ACT=/usr/libexec/tentacle-act",
                    format!("ACT={root}/libexec/tentacle-act"),
                ),
                ("/run/tentacle-", format!("{root}/run/tentacle-")),
            ] {
                assert!(s.contains(from), "{from}");
                s = s.replace(from, &to);
            }
            put(&d, "dist/install.sh", &s);
            let st = |n: &str, body: &str| script(&d.join("stubs").join(n), body);
            st("id", "[ \"$1\" = -u ] && echo 0; exit 0");
            st("systemctl", "exit 0");
            st(
                "install",
                "a=(); while [ $# -gt 0 ]; do case \"$1\" in -o|-g) shift 2 ;; *) a+=(\"$1\"); shift ;; esac; done; exec /usr/bin/install \"${a[@]}\"",
            );
            // bash, for the array
            let p = d.join("stubs/install");
            let t = std::fs::read_to_string(&p)
                .unwrap()
                .replace("#!/bin/sh", "#!/bin/bash");
            std::fs::write(p, t).unwrap();
            // a `sync` that fails stands for the power going off there
            st(
                "sync",
                "case \"$1\" in *\"${CUT_AT:-no-cut}\") exit 1 ;; esac; exec /bin/sync \"$@\"",
            );
            let target = format!("{}-unknown-linux-musl", std::env::consts::ARCH);
            let name = format!("tentacle-{V}-{target}");
            for b in ["tentacle", "tentacle-act"] {
                script(
                    &d.join("pack").join(&name).join(b),
                    &format!("[ \"$1\" != --version ] || echo '{b} {V}'"),
                );
            }
            let tar = format!("{name}.tar.gz");
            let ok = Command::new("bash")
                .args(["-c", &format!("cd '{p}' && tar -czf '../{tar}' '{name}' && cd .. && sha256sum '{tar}' > SHA256SUMS", p = d.join("pack").display())])
                .status()
                .unwrap();
            assert!(ok.success());
            let b = Device { d };
            b.old();
            b
        }

        /// A device that runs an older version, with a hand-installed act.
        fn old(&self) {
            script(&self.d.join("root/bin/tentacle"), "echo 'tentacle 0.0.1'");
            put(&self.d, "root/units/tentacle.service", "old unit");
            put(&self.d, "root/units/tentacle-act@.service", "old act unit");
            put(&self.d, "root/libexec/tentacle-act", "old act");
            put(&self.d, "root/etc/tentacle.toml", "kept");
            std::fs::create_dir_all(self.d.join("root/run")).unwrap();
        }

        fn read(&self, f: &str) -> String {
            std::fs::read_to_string(self.d.join("root").join(f)).unwrap()
        }

        fn install(&self, cut_at: &str) -> bool {
            let tar = format!(
                "tentacle-{V}-{}-unknown-linux-musl.tar.gz",
                std::env::consts::ARCH
            );
            let path = format!(
                "{}:{}",
                self.d.join("stubs").display(),
                std::env::var("PATH").unwrap()
            );
            let o = Command::new("bash")
                .arg(self.d.join("dist/install.sh"))
                .args(["--version", V, "--attested-elsewhere", "--tarball"])
                .arg(self.d.join(tar))
                .arg("--sums")
                .arg(self.d.join("SHA256SUMS"))
                .env("PATH", path)
                .env("CUT_AT", cut_at)
                .output()
                .unwrap();
            if !o.status.success() {
                eprintln!("{}", String::from_utf8_lossy(&o.stderr));
            }
            o.status.success()
        }

        fn leftovers(&self) -> Vec<String> {
            ["bin", "units", "libexec", "etc"]
                .iter()
                .flat_map(|d| std::fs::read_dir(self.d.join("root").join(d)).unwrap())
                .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                .filter(|n| n.ends_with(".new"))
                .collect()
        }
    }

    #[test]
    fn files_are_replaced_in_one_step_and_the_old_ones_kept() {
        let b = Device::new("install-ok");
        let held = std::fs::File::open(b.d.join("root/units/tentacle.service")).unwrap();
        let ino = std::fs::metadata(b.d.join("root/bin/tentacle"))
            .unwrap()
            .ino();
        assert!(b.install("no-cut"));
        assert_eq!(
            std::io::read_to_string(held).unwrap(),
            "old unit",
            "not rewritten"
        );
        assert_ne!(
            std::fs::metadata(b.d.join("root/bin/tentacle"))
                .unwrap()
                .ino(),
            ino
        );
        assert!(b.read("bin/tentacle").contains(V));
        assert!(b.read("bin/tentacle.prev").contains("0.0.1"));
        assert!(b.read("units/tentacle.service").contains("[Service]"));
        assert_eq!(b.read("units/tentacle.service.prev"), "old unit");
        // an installed act is updated, with its unit; no socket appears
        assert!(b.read("libexec/tentacle-act").contains(V));
        assert_eq!(b.read("libexec/tentacle-act.prev"), "old act");
        assert!(b.read("units/tentacle-act@.service").contains("[Service]"));
        assert!(!b.d.join("root/units/tentacle-act.socket").exists());
        assert_eq!(b.read("etc/tentacle.toml"), "kept");
        assert!(!b.d.join("root/etc/install-unfinished").exists());
        assert!(b.leftovers().is_empty(), "{:?}", b.leftovers());
    }

    #[test]
    fn a_cut_before_the_program_keeps_the_old_one_and_the_old_units() {
        let b = Device::new("install-cut");
        assert!(!b.install("/bin/tentacle.new"));
        assert!(
            b.read("bin/tentacle").contains("0.0.1"),
            "the program is whole"
        );
        assert!(b.d.join("root/etc/install-unfinished").exists());
        assert!(b.leftovers().is_empty(), "{:?}", b.leftovers());
        // the next try must not take the new unit for the old program's
        assert!(b.install("no-cut"));
        assert_eq!(b.read("units/tentacle.service.prev"), "old unit");
        assert!(b.read("bin/tentacle").contains(V));
    }
}

/// The manual verify path checks what the fleet updater checks.
#[cfg(target_os = "linux")]
#[test]
fn verify_release_checks_the_tag_the_digest_and_the_installer() {
    let d = tmp("verify");
    let sha = "a".repeat(40);
    let name = "tentacle-9.9.9-aarch64-unknown-linux-musl";
    put(
        &d,
        &format!("pack/{name}/dist/install.sh"),
        "the installer\n",
    );
    let ok = std::process::Command::new("bash")
        .args(["-c", &format!("cd '{p}' && tar -czf ../{name}.tar.gz {name} && cd .. && sha256sum {name}.tar.gz > SHA256SUMS", p = d.join("pack").display())])
        .status()
        .unwrap();
    assert!(ok.success());
    script(
        &d.join("stubs/curl"),
        &format!("cp '{}'/\"$(basename \"$4\")\" \"$3\"", d.display()),
    );
    script(
        &d.join("stubs/gh"),
        &format!(
            "d='{d}'\ncase \"$*\" in\n*commits/*) echo {sha} ;;\n*compare/*) cat \"$d/status\" ;;\n*contents/*) cat \"$d/at-tag\" ;;\nattestation*) echo \"$*\" >> \"$d/attested\" ;;\nesac",
            d = d.display()
        ),
    );
    let run = |status: &str, at_tag: &str| {
        put(&d, "status", status);
        put(&d, "at-tag", at_tag);
        let path = format!(
            "{}:{}",
            d.join("stubs").display(),
            std::env::var("PATH").unwrap()
        );
        std::process::Command::new("bash")
            .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("dist/verify-release.sh"))
            .args(["--version", "9.9.9", "--out"])
            .arg(d.join("out"))
            .env("PATH", path)
            .output()
            .unwrap()
            .status
            .success()
    };
    assert!(run("ahead", "the installer\n"));
    let attested = std::fs::read_to_string(d.join("attested")).unwrap();
    assert!(
        attested.contains(&format!("--source-digest {sha}")),
        "{attested}"
    );
    assert!(!run("diverged", "the installer\n"), "a tag off main");
    assert!(
        !run("ahead", "another installer\n"),
        "a different installer"
    );
}

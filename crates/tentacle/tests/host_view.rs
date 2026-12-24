//! What the Tentacle sees of the machine it runs on (FT-1574, FT-1580) and
//! how it is put there (FT-1575, FT-1572 in `tentacle-act`, FT-1582).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use kora_core::{Event, Severity};
use tentacle::collectors::Poll;
use tentacle::collectors::kmsg::parse_record;
use tentacle::collectors::metrics::{
    FIELD_LIST_CUT, FIELD_ZFS_QUIET, Metrics, arc_reclaimable_kb, parse_mountinfo,
};
use tentacle::conditions::{Conditions, DiskSample};
use tentacle::pipeline::{Out, Pipeline, Settings};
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

/// A prober whose `zpool` and `df` give these percentages.
fn zfs_prober(d: &Path, pool: u32, own: u32) -> Prober {
    script(
        &d.join("zpool"),
        &format!("printf 'tank\\t100\\t{pool}\\t{}\\n'", 100 - pool),
    );
    let free = 100 - own;
    script(
        &d.join("df"),
        &format!(
            "echo head; shift; for m in \"$@\"; do echo \"x 100 {own} {free} {own}% $m\"; done"
        ),
    );
    prober(d)
        .with_zpool(d.join("zpool").to_str().unwrap())
        .with_df(d.join("df").to_str().unwrap())
}

#[test]
fn a_zfs_disk_check_is_answered_by_its_pool() {
    let d = tmp("probe-zfs");
    put(
        &d,
        "proc/self/mountinfo",
        "40 1 0:50 / /tank rw - zfs tank rw\n",
    );
    let p = zfs_prober(&d, 95, 1);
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

static QUOTA_FREE: AtomicU64 = AtomicU64::new(0);

/// `…/full` is a dataset at its quota; everything else has room.
fn one_at_quota(p: &Path) -> Result<FsStat, String> {
    let avail = if p.ends_with("full") {
        QUOTA_FREE.load(Ordering::Relaxed)
    } else {
        990
    };
    Ok(FsStat {
        total: 1000,
        avail,
        free: avail,
        inodes_free: 10,
    })
}

#[test]
fn a_dataset_at_its_quota_is_reported_and_closed_while_it_stays_mounted() {
    let d = tmp("quota");
    put(
        &d,
        "proc/self/mountinfo",
        "40 1 0:50 / /tank rw - zfs tank rw\n41 1 0:51 / /tank/full rw - zfs tank/full rw\n",
    );
    let mut m = metrics(&d, || Ok("tank\t1000\t100\t900\n".into()))
        .with_statvfs(one_at_quota)
        .with_disk_limit(90.0);
    let mut s = Settings::new("DV-0");
    s.disk_full_pct = 90.0;
    let mut p = Pipeline::new(s, 0).unwrap();
    let mut said = Vec::new();
    let mut run = |m: &mut Metrics, n: i64| {
        let mut out = Vec::new();
        m.poll("DV-0", T0 + n * MIN5, &mut out).unwrap();
        for e in out {
            for o in p.process(e, T0 + n * MIN5) {
                if let Out::Event(e) = o {
                    assert!(!e.fields.contains_key(FIELD_ZFS_QUIET), "never sent");
                    if e.message.starts_with("disk ") && !e.message.starts_with("disk sample") {
                        said.push(e.message);
                    }
                }
            }
        }
    };
    for n in 0..3 {
        run(&mut m, n);
    }
    // under the limit again: no sample of its own, and still mounted
    QUOTA_FREE.store(990, Ordering::Relaxed);
    for n in 3..12 {
        run(&mut m, n);
    }
    assert_eq!(said.len(), 2, "{said:?}");
    assert!(said[0].contains("/tank/full nearly full"), "{said:?}");
    assert!(said[1].contains("/tank/full is back under"), "{said:?}");
}

#[test]
fn a_pool_mounted_at_the_root_is_sampled_there() {
    let d = tmp("root-pool");
    put(
        &d,
        "proc/self/mountinfo",
        "40 1 0:50 / /rpool rw - zfs rpool rw\n41 1 0:51 / / rw - zfs rpool/ROOT/os rw\n",
    );
    let mut m = metrics(&d, || Ok("rpool\t1000\t500\t500\n".into()));
    let (disks, _) = round(&mut m, 0);
    assert_eq!(disks.len(), 1);
    assert_eq!(field(&disks[0], "mount"), "/");
}

#[test]
fn a_zfs_check_says_yes_for_a_dataset_at_its_quota_in_a_roomy_pool() {
    let d = tmp("probe-quota");
    put(
        &d,
        "proc/self/mountinfo",
        "40 1 0:50 / /tank rw - zfs tank/q rw\n",
    );
    let p = zfs_prober(&d, 10, 100);
    assert_eq!(p.answer("disk_used_above:/tank:90", T0), Some(true));
    let p = zfs_prober(&d, 10, 20);
    assert_eq!(p.answer("disk_used_above:/tank:90", T0 + MIN5), Some(false));
}

#[test]
fn ext4_that_may_have_gone_read_only_unsaid_is_not_called_writable() {
    let d = tmp("ext4");
    put(
        &d,
        "proc/1/mountinfo",
        "22 1 8:1 / /a rw - ext4 /dev/sdX1 rw,emergency_ro\n\
         23 1 8:2 / /b rw - ext4 /dev/sdX2 rw,shutdown\n\
         24 1 8:3 / /c rw - ext4 /dev/sdX3 rw\n\
         25 1 8:4 / /e rw - ext4 /dev/sdX4 rw\n\
         26 24 8:3 /sub /bind ro,relatime - ext4 /dev/sdX3 rw\n",
    );
    for (dev, name, errors) in [("8:3", "sdX3", "0\n"), ("8:4", "sdX4", "3\n")] {
        put(&d, &format!("sys/block/{name}/fs/ext4/unused"), "");
        put(&d, &format!("sys/fs/ext4/{name}/errors_count"), errors);
        std::fs::create_dir_all(d.join("sys/dev/block")).unwrap();
        std::os::unix::fs::symlink(
            d.join(format!("sys/block/{name}")),
            d.join(format!("sys/dev/block/{dev}")),
        )
        .unwrap();
    }
    let p = prober(&d);
    for gone in ["/a", "/b"] {
        assert_eq!(p.answer(&format!("mount_readonly:{gone}"), T0), Some(true));
        assert_eq!(p.answer(&format!("mount_writable:{gone}"), T0), Some(false));
    }
    assert_eq!(p.answer("mount_writable:/c", T0), Some(true));
    // a read-only bind mount of a writable file system
    assert_eq!(p.answer("mount_readonly:/bind", T0), Some(false));
    assert_eq!(p.answer("mount_writable:/e", T0), None);
    assert_eq!(p.answer("mount_readonly:/e", T0), None);
    assert_eq!(p.answer("mount_present:/e", T0), Some(true));
    // the disk samples read the same words
    let m = parse_mountinfo("22 1 8:1 / /a rw - ext4 /dev/sdX1 rw,emergency_ro\n");
    assert!(m[0].read_only);
}

#[test]
fn the_kernels_own_ext4_lines_reach_their_playbooks() {
    let mut p = Pipeline::new(Settings::new("DV-0"), 0).unwrap();
    for (line, playbook) in [
        (
            "2,100,1000,-;EXT4-fs (sdb1): Remounting filesystem read-only",
            "fs_readonly",
        ),
        (
            "3,101,2000,-;EXT4-fs error (device sdb1): ext4_find_entry:1455: inode #2: comm ls: reading directory lblock 0",
            "ext4_errors",
        ),
    ] {
        let r = parse_record("DV-0", line.as_bytes(), T0).unwrap();
        let out = p.process(r.event, T0);
        assert!(
            out.iter()
                .any(|o| matches!(o, Out::WouldHave(w) if w.playbook == playbook)),
            "{playbook}"
        );
    }
}

#[test]
fn a_report_from_dataset_figures_is_closed_by_them() {
    let mut c = Conditions::default();
    let mut feed = |n: i64, pct: f64| {
        let mut out = Vec::new();
        let d = DiskSample {
            mount: "/tank",
            key: "/tank",
            used_pct: pct,
            read_only: false,
            partial: true,
            pool: false,
            fullest: None,
        };
        c.disk("DV-0", T0 + n * MIN5, d, 90.0, &mut out);
        out.len()
    };
    assert_eq!(feed(0, 95.0) + feed(1, 95.0), 1);
    assert_eq!(feed(2, 40.0) + feed(3, 40.0), 1, "cleared");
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
                pool: !partial,
                fullest: None,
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
                ("/etc/sysusers.d", format!("{root}/sysusers.d")),
            ] {
                assert!(s.contains(from), "{from}");
                s = s.replace(from, &to);
            }
            put(&d, "dist/install.sh", &s);
            Device { d: d.clone() }.stubs();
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

        /// Root's commands, stood in for.
        fn stubs(&self) {
            let st = |n: &str, body: &str| script(&self.d.join("stubs").join(n), body);
            st("id", "[ \"$1\" = -u ] && echo 0; exit 0");
            st("systemctl", "exit 0");
            st(
                "install",
                "a=(); while [ $# -gt 0 ]; do case \"$1\" in -o|-g) shift 2 ;; *) a+=(\"$1\"); shift ;; esac; done; exec /usr/bin/install \"${a[@]}\"",
            );
            // bash, for the array
            let p = self.d.join("stubs/install");
            let t = std::fs::read_to_string(&p)
                .unwrap()
                .replace("#!/bin/sh", "#!/bin/bash");
            std::fs::write(p, t).unwrap();
            // a `sync` that fails stands for the power going off there
            st(
                "sync",
                "case \"$1\" in *\"${CUT_AT:-no-cut}\") exit 1 ;; esac; exec /bin/sync \"$@\"",
            );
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
            self.run(cut_at, &[])
        }

        fn run(&self, cut_at: &str, more: &[&str]) -> bool {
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
                .args(more)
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

    /// `bin`, the units and act: each file's text.
    fn files(b: &Device) -> Vec<String> {
        [
            "bin/tentacle",
            "libexec/tentacle-act",
            "units/tentacle.service",
            "units/tentacle-act@.service",
        ]
        .iter()
        .map(|f| b.read(f))
        .collect()
    }

    /// Every command that changes a file stops working after the first N of
    /// them, for each N: the power going off at each step.
    #[test]
    fn a_cut_after_any_step_leaves_whole_files_and_the_old_set_to_go_back_to() {
        let good = Device::new("cut-none");
        assert!(good.install("no-cut"));
        let new = files(&good);
        let mut finished = false;
        for n in 0..200 {
            let b = Device::new(&format!("cut-{n}"));
            let old = files(&b);
            for (name, real) in [
                ("sync", "/bin/sync"),
                ("mv", "/bin/mv"),
                ("rm", "/bin/rm"),
                ("install", "/usr/bin/install"),
            ] {
                script(
                    &b.d.join("stubs").join(name),
                    &format!(
                        "c='{d}/count'; k=$(cat \"$c\" 2>/dev/null || echo 0); echo $((k+1)) > \"$c\"\n\
                         [ \"$k\" -lt {n} ] || exit 1\n\
                         {strip}exec {real} \"$@\"",
                        d = b.d.display(),
                        strip = if name == "install" {
                            // no right to give a file away here
                            "o=; for a; do shift; case \"$o$a\" in -o|-g) o=x; continue ;; x*) o=; continue ;; esac; set -- \"$@\" \"$a\"; done\n"
                        } else {
                            ""
                        },
                    ),
                );
            }
            let done = b.install("no-cut");
            let now = files(&b);
            for i in 0..now.len() {
                assert!(
                    now[i] == old[i] || now[i] == new[i],
                    "cut {n}: a file is neither old nor new: {:?}",
                    now[i]
                );
            }
            if now[0] == new[0] {
                assert_eq!(now, new, "cut {n}: the program goes in last");
            }
            // the next try, with the power on
            std::fs::remove_dir_all(b.d.join("stubs")).unwrap();
            b.stubs();
            assert!(b.install("no-cut"), "cut {n}: the next try");
            assert_eq!(files(&b), new, "cut {n}");
            for (prev, i) in [
                ("bin/tentacle.prev", 0),
                ("libexec/tentacle-act.prev", 1),
                ("units/tentacle.service.prev", 2),
                ("units/tentacle-act@.service.prev", 3),
            ] {
                assert_eq!(b.read(prev), old[i], "cut {n}: {prev}");
            }
            if done {
                finished = true;
                break;
            }
        }
        assert!(finished, "the install never got through");
    }

    #[test]
    fn a_pikvm_goes_back_to_read_only_even_when_cleaning_up_fails() {
        let b = Device::new("pikvm-ro");
        let dist = Path::new(env!("CARGO_MANIFEST_DIR")).join("dist");
        for f in [
            "pikvm/tentacle.pikvm.toml",
            "pikvm/tentacle.service.d/pikvm.conf",
            "pikvm/sysusers.d/tentacle.conf",
        ] {
            let text = std::fs::read_to_string(dist.join(f)).unwrap();
            put(&b.d, &format!("dist/{f}"), &text);
        }
        let st = |n: &str, body: String| script(&b.d.join("stubs").join(n), &body);
        st("rw", "exit 0".into());
        st("ro", format!("touch '{}/went-ro'", b.d.display()));
        st("systemd-sysusers", "exit 0".into());
        st("rm", "exit 1".into());
        assert!(!b.run("no-cut", &["--pikvm"]));
        assert!(b.d.join("went-ro").exists(), "left writable");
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

/// Two pools, one at 89% and one at 92%, each with a small root dataset and
/// one holding nearly everything. Neither has a quota, so both datasets of a
/// pool have the same free: the pool's less its slop.
fn slop_figures(p: &Path) -> Result<FsStat, String> {
    let (used, avail) = match p.to_str().unwrap_or("") {
        "/a" => (1, 79),
        "/a/big" => (889, 79),
        "/b" => (1, 49),
        _ => (919, 49),
    };
    Ok(FsStat {
        total: used + avail,
        avail,
        free: avail,
        inodes_free: 10,
    })
}

#[test]
fn zfs_slop_alone_gives_no_second_report() {
    for (root, pool) in [("/a", "p\t1000\t890\t110\n"), ("/b", "p\t1000\t920\t80\n")] {
        // with the pool's own dataset mounted, and the big one alone
        for alone in [false, true] {
            let d = tmp(&format!("slop{}-{alone}", &root[1..]));
            let mut table = format!("41 1 0:51 / {root}/big rw - zfs p/big rw\n");
            if !alone {
                table += &format!("40 1 0:50 / {root} rw - zfs p rw\n");
            }
            put(&d, "proc/self/mountinfo", &table);
            let out = pool.to_string();
            let mut m = metrics(&d, move || Ok(out.clone())).with_statvfs(slop_figures);
            let (disks, _) = round(&mut m, 0);
            assert_eq!(disks.len(), 1, "{root} {alone}: {disks:?}");
            assert_eq!(field(&disks[0], "zfs"), "pool", "{root} {alone}");
            // the big dataset's own fill, which is more than the pool's
            let want = if root == "/a" { "91.8" } else { "94.9" };
            assert_eq!(field(&disks[0], "used_pct"), want, "{root} {alone}");
        }
    }
}

#[test]
fn the_check_takes_slop_for_slop_too() {
    let d = tmp("probe-slop");
    put(
        &d,
        "proc/self/mountinfo",
        "40 1 0:50 / /a rw - zfs p rw\n41 1 0:51 / /a/big rw - zfs p/big rw\n",
    );
    script(&d.join("zpool"), "printf 'p\\t1000\\t890\\t110\\n'");
    script(
        &d.join("df"),
        "echo head; shift; for m in \"$@\"; do case $m in /a) echo \"p 80 1 79 2% $m\" ;; *) echo \"p/big 968 889 79 92% $m\" ;; esac; done",
    );
    let p = prober(&d)
        .with_zpool(d.join("zpool").to_str().unwrap())
        .with_df(d.join("df").to_str().unwrap());
    assert_eq!(p.answer("disk_used_above:/a/big:90", T0), Some(true));
    assert_eq!(p.answer("disk_used_above:/a:90", T0), Some(true));
    assert_eq!(p.answer("disk_used_above:/a:93", T0 + MIN5), Some(false));
}

static CUT_FREE: AtomicU64 = AtomicU64::new(0);

fn cut_figures(p: &Path) -> Result<FsStat, String> {
    let avail = if p.ends_with("zz/full") {
        CUT_FREE.load(Ordering::Relaxed)
    } else {
        990
    };
    Ok(FsStat {
        total: 1000,
        avail,
        free: avail,
        inodes_free: 10,
    })
}

#[test]
fn a_report_past_the_lists_end_is_not_closed_as_unmounted() {
    let d = tmp("cut-list");
    let few = "40 1 0:50 / /tank rw - zfs tank rw\n\
               41 1 0:51 / /tank/zz/full rw - zfs tank/zz/full rw\n";
    let many: String = (0..300)
        .map(|i| {
            format!(
                "{} 1 0:{} / /tank/d{i:03} rw - zfs tank/d{i:03} rw\n",
                100 + i,
                100 + i
            )
        })
        .collect();
    put(&d, "proc/self/mountinfo", few);
    let mut m = metrics(&d, || Ok("tank\t1000\t100\t900\n".into()))
        .with_statvfs(cut_figures)
        .with_disk_limit(90.0);
    let mut s = Settings::new("DV-0");
    s.disk_full_pct = 90.0;
    let mut p = Pipeline::new(s, 0).unwrap();
    let mut said = Vec::new();
    let mut run = |m: &mut Metrics, n: i64, said: &mut Vec<String>| {
        let mut out = Vec::new();
        m.poll("DV-0", T0 + n * MIN5, &mut out).unwrap();
        for e in out {
            for o in p.process(e, T0 + n * MIN5) {
                if let Out::Event(e) = o {
                    assert!(!e.fields.contains_key(FIELD_LIST_CUT), "never sent");
                    if e.message.starts_with("disk ") && !e.message.starts_with("disk sample") {
                        said.push(e.message);
                    }
                }
            }
        }
    };
    for n in 0..3 {
        run(&mut m, n, &mut said);
    }
    assert_eq!(said.len(), 1, "{said:?}");
    CUT_FREE.store(990, Ordering::Relaxed);
    put(&d, "proc/self/mountinfo", &format!("{few}{many}"));
    for n in 3..15 {
        run(&mut m, n, &mut said);
    }
    assert_eq!(said.len(), 1, "not in the list is not gone: {said:?}");
    put(&d, "proc/self/mountinfo", few);
    for n in 15..19 {
        run(&mut m, n, &mut said);
    }
    assert!(said[1].contains("back under"), "{said:?}");
}

static ROOT_QUOTA_FREE: AtomicU64 = AtomicU64::new(0);

/// `quota=800G` on the root of a 1 TB pool: nothing in it has room.
fn root_quota(p: &Path) -> Result<FsStat, String> {
    let avail = ROOT_QUOTA_FREE.load(Ordering::Relaxed);
    let used = if p.ends_with("data") { 800 } else { 1 };
    Ok(FsStat {
        total: used + avail,
        avail,
        free: avail,
        inodes_free: 10,
    })
}

/// What the pipeline says about disks in these rounds.
fn disk_reports(m: &mut Metrics, p: &mut Pipeline, rounds: std::ops::Range<i64>) -> Vec<String> {
    let mut said = Vec::new();
    for n in rounds {
        let mut out = Vec::new();
        m.poll("DV-0", T0 + n * MIN5, &mut out).unwrap();
        for e in out {
            for o in p.process(e, T0 + n * MIN5) {
                if let Out::Event(e) = o
                    && e.message.starts_with("disk ")
                    && !e.message.starts_with("disk sample")
                {
                    said.push(e.message);
                }
            }
        }
    }
    said
}

fn pipeline_at_90() -> Pipeline {
    let mut s = Settings::new("DV-0");
    s.disk_full_pct = 90.0;
    Pipeline::new(s, 0).unwrap()
}

const TANK_AND_DATA: &str =
    "40 1 0:50 / /tank rw - zfs tank rw\n41 1 0:51 / /tank/data rw - zfs tank/data rw\n";

#[test]
fn a_quota_over_the_whole_pool_is_reported_once_and_closed_when_room_is_back() {
    let d = tmp("root-quota");
    put(&d, "proc/self/mountinfo", TANK_AND_DATA);
    let mut m = metrics(&d, || Ok("tank\t1000\t800\t200\n".into()))
        .with_statvfs(root_quota)
        .with_disk_limit(90.0);
    let mut p = pipeline_at_90();
    let said = disk_reports(&mut m, &mut p, 0..4);
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(said[0].contains("/tank nearly full"), "{said:?}");
    ROOT_QUOTA_FREE.store(800, Ordering::Relaxed);
    let said = disk_reports(&mut m, &mut p, 4..10);
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(said[0].contains("/tank is back under"), "{said:?}");
}

/// A reservation holds the pool's room: the pool's own dataset is all but
/// empty, the other one is nearly full with what it was left.
fn reserved(p: &Path) -> Result<FsStat, String> {
    let used = if p.ends_with("data") { 190 } else { 1 };
    Ok(FsStat {
        total: used + 10,
        avail: 10,
        free: 10,
        inodes_free: 10,
    })
}

#[test]
fn a_reservation_that_leaves_no_room_is_reported_on_the_pool() {
    let d = tmp("reserved");
    put(&d, "proc/self/mountinfo", TANK_AND_DATA);
    let mut m = metrics(&d, || Ok("tank\t1000\t200\t800\n".into())).with_statvfs(reserved);
    let (disks, _) = round(&mut m, 0);
    assert_eq!(disks.len(), 1, "{disks:?}");
    assert_eq!(field(&disks[0], "mount"), "/tank");
    assert_eq!(field(&disks[0], "used_pct"), "95");
    assert_eq!(field(&disks[0], "free_bytes"), "10");
    assert_eq!(field(&disks[0], "fullest"), "/tank/data");
}

/// `quota=900G` on the only mounted dataset of a 1000G pool, or 920G.
fn lone_quota(p: &Path) -> Result<FsStat, String> {
    let (used, avail) = if p.ends_with("q920") {
        (828, 92)
    } else {
        (855, 45)
    };
    Ok(FsStat {
        total: used + avail,
        avail,
        free: avail,
        inodes_free: 10,
    })
}

#[test]
fn a_dataset_mounted_alone_is_reported_at_its_own_fill() {
    for (target, pool, fill) in [
        ("/q900", "tank\t1000\t855\t145\n", "95"),
        ("/q920", "tank\t1000\t828\t172\n", "90"),
    ] {
        let d = tmp(&format!("lone{}", &target[1..]));
        put(
            &d,
            "proc/self/mountinfo",
            &format!("40 1 0:50 / {target} rw - zfs tank/q rw\n"),
        );
        let out = pool.to_string();
        let mut m = metrics(&d, move || Ok(out.clone())).with_statvfs(lone_quota);
        let said = disk_reports(&mut m, &mut pipeline_at_90(), 0..3);
        assert_eq!(said.len(), 1, "{said:?}");
        assert!(
            said[0].contains(&format!("{target} nearly full: {fill}% used")),
            "{said:?}"
        );
    }
}

/// Used of 1000 by `/tank/a` and `/tank/b`, under one quota with the root.
static A_USED: AtomicU64 = AtomicU64::new(975);
static B_USED: AtomicU64 = AtomicU64::new(100);

fn shared_quota(p: &Path) -> Result<FsStat, String> {
    let used = if p.ends_with("a") {
        A_USED.load(Ordering::Relaxed)
    } else if p.ends_with("b") {
        B_USED.load(Ordering::Relaxed)
    } else {
        1
    };
    // every dataset has the same room left: what the fullest does not use
    let most = A_USED
        .load(Ordering::Relaxed)
        .max(B_USED.load(Ordering::Relaxed));
    let avail = 1000 - most;
    Ok(FsStat {
        total: used + avail,
        avail,
        free: avail,
        inodes_free: 10,
    })
}

#[test]
fn the_pools_report_follows_its_fullest_dataset_without_reopening() {
    let d = tmp("shared-quota");
    put(
        &d,
        "proc/self/mountinfo",
        "40 1 0:50 / /tank rw - zfs tank rw\n\
         41 1 0:51 / /tank/a rw - zfs tank/a rw\n\
         42 1 0:52 / /tank/b rw - zfs tank/b rw\n",
    );
    let mut m = metrics(&d, || Ok("tank\t2000\t1000\t1000\n".into()))
        .with_statvfs(shared_quota)
        .with_disk_limit(90.0);
    let mut p = pipeline_at_90();
    let said = disk_reports(&mut m, &mut p, 0..3);
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(said[0].contains("/tank nearly full"), "{said:?}");
    assert!(said[0].contains("(in /tank/a)"), "{said:?}");
    // another one is the fullest now, at 96%: the same report
    A_USED.store(100, Ordering::Relaxed);
    B_USED.store(960, Ordering::Relaxed);
    let said = disk_reports(&mut m, &mut p, 3..9);
    assert!(said.is_empty(), "{said:?}");
    // under the close limit of 87%
    B_USED.store(500, Ordering::Relaxed);
    let said = disk_reports(&mut m, &mut p, 9..15);
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(said[0].contains("/tank is back under"), "{said:?}");
}

/// `quota=100G` on a pool's root, in a 1000G pool that is 40% full: the
/// pool's own dataset holds nothing, `data` has used 98 of the 100.
static HELD_USED: AtomicU64 = AtomicU64::new(98);

fn quota_over_two(p: &Path) -> Result<FsStat, String> {
    let data = HELD_USED.load(Ordering::Relaxed);
    let used = if p.ends_with("data") { data } else { 0 };
    let avail = 100 - data;
    Ok(FsStat {
        total: used + avail,
        avail,
        free: avail,
        inodes_free: 10,
    })
}

/// `data` is the file system's own options (after ` - `), which is where
/// read-only is read from.
fn tank_and_data(data: &str) -> String {
    format!(
        "40 1 0:50 / /tank rw - zfs tank rw\n\
         41 1 0:51 / /tank/data rw - zfs tank/data {data}\n"
    )
}

#[test]
fn a_full_dataset_set_read_only_keeps_the_report_open() {
    let d = tmp("ro-later");
    put(&d, "proc/self/mountinfo", &tank_and_data("rw"));
    let mut m = metrics(&d, || Ok("tank\t1000\t400\t600\n".into()))
        .with_statvfs(quota_over_two)
        .with_disk_limit(90.0);
    let mut p = pipeline_at_90();
    let said = disk_reports(&mut m, &mut p, 0..4);
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(said[0].contains("/tank nearly full: 98% used"), "{said:?}");
    put(&d, "proc/self/mountinfo", &tank_and_data("ro"));
    let (disks, _) = round(&mut m, 4);
    assert_eq!(field(&disks[0], "used_pct"), "40", "{disks:?}");
    let said = disk_reports(&mut m, &mut p, 4..12);
    assert!(said.is_empty(), "{said:?}");
    // room again, still read-only: now it ends
    HELD_USED.store(10, Ordering::Relaxed);
    let said = disk_reports(&mut m, &mut p, 12..16);
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(said[0].contains("/tank is back under"), "{said:?}");
    // full and read-only from the start: never reported
    HELD_USED.store(98, Ordering::Relaxed);
    let d = tmp("ro-start");
    put(&d, "proc/self/mountinfo", &tank_and_data("ro"));
    let mut m = metrics(&d, || Ok("tank\t1000\t400\t600\n".into()))
        .with_statvfs(quota_over_two)
        .with_disk_limit(90.0);
    let said = disk_reports(&mut m, &mut pipeline_at_90(), 0..6);
    assert!(said.is_empty(), "{said:?}");
}

static KEPT_USED: AtomicU64 = AtomicU64::new(98);

/// `old` and the snapshot are full whatever happens; all have the same room.
fn full_read_only_beside(p: &Path) -> Result<FsStat, String> {
    let data = KEPT_USED.load(Ordering::Relaxed);
    let used = if p.ends_with("data") {
        data
    } else if p.ends_with("old") || p.ends_with("day") {
        4000
    } else {
        0
    };
    Ok(FsStat {
        total: used + 100 - data,
        avail: 100 - data,
        free: 100 - data,
        inodes_free: 10,
    })
}

#[test]
fn a_mount_that_was_never_writable_holds_no_report_open() {
    let d = tmp("ro-beside");
    let table = tank_and_data("rw")
        + "42 1 0:52 / /tank/old ro - zfs tank/old ro\n\
           43 1 0:53 / /tank/.zfs/snapshot/day ro - zfs tank/data@day ro\n";
    put(&d, "proc/self/mountinfo", &table);
    let mut m = metrics(&d, || Ok("tank\t1000\t400\t600\n".into()))
        .with_statvfs(full_read_only_beside)
        .with_disk_limit(90.0);
    let mut p = pipeline_at_90();
    let said = disk_reports(&mut m, &mut p, 0..4);
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(said[0].contains("(in /tank/data)"), "{said:?}");
    KEPT_USED.store(10, Ordering::Relaxed);
    let said = disk_reports(&mut m, &mut p, 4..8);
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(said[0].contains("/tank is back under"), "{said:?}");
}

/// FT-1863: a report open since before the state file recorded what it was
/// about is kept by the read-only datasets found full then.
#[test]
fn a_report_from_an_older_state_file_is_about_what_is_held() {
    let mut c = Conditions::default();
    let mut out = Vec::new();
    let full = |t: i64| {
        (
            t,
            DiskSample {
                mount: "/tank",
                key: "/tank",
                used_pct: 98.0,
                read_only: false,
                partial: false,
                pool: true,
                fullest: None,
            },
        )
    };
    // nothing is open: nothing is held
    assert!(!c.disk_was_about("/tank", "/tank/data"));
    for n in 0..3 {
        let (t, d) = full(T0 + n * MIN5);
        c.disk("DV-0", t, d, 90.0, &mut out);
    }
    assert_eq!(out.len(), 1);
    assert!(c.disk_was_about("/tank", "/tank/data"));
    // recorded: another mount that turns up later holds nothing
    assert!(!c.disk_was_about("/tank", "/tank/other"));
    assert!(c.disk_was_about("/tank", "/tank/other\0/tank/data"));
}

static TWO_A: AtomicU64 = AtomicU64::new(98);
static TWO_B: AtomicU64 = AtomicU64::new(38);

/// `a` and `b` of a pool, each with the same little room left.
fn two_datasets(p: &Path) -> Result<FsStat, String> {
    let used = if p.ends_with("a") {
        TWO_A.load(Ordering::Relaxed)
    } else if p.ends_with("b") {
        TWO_B.load(Ordering::Relaxed)
    } else {
        0
    };
    Ok(FsStat {
        total: used + 2,
        avail: 2,
        free: 2,
        inodes_free: 10,
    })
}

/// FT-1863: what is reported while a read-only dataset holds the report is
/// recorded too, so it holds the report once it is read-only itself.
#[test]
fn a_dataset_reported_while_another_holds_is_held_later() {
    let table = |a: &str, b: &str| {
        format!(
            "40 1 0:50 / /tank rw - zfs tank rw\n\
             41 1 0:51 / /tank/a rw - zfs tank/a {a}\n\
             42 1 0:52 / /tank/b rw - zfs tank/b {b}\n"
        )
    };
    let d = tmp("ro-two");
    put(&d, "proc/self/mountinfo", &table("rw", "rw"));
    let mut m = metrics(&d, || Ok("tank\t1000\t400\t600\n".into()))
        .with_statvfs(two_datasets)
        .with_disk_limit(90.0);
    let mut p = pipeline_at_90();
    let said = disk_reports(&mut m, &mut p, 0..4);
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(said[0].contains("(in /tank/a)"), "{said:?}");
    put(&d, "proc/self/mountinfo", &table("ro", "rw"));
    let said = disk_reports(&mut m, &mut p, 4..8);
    assert!(said.is_empty(), "{said:?}");
    // `a` is cleaned up; `b`, now read-only, is still full
    TWO_A.store(0, Ordering::Relaxed);
    put(&d, "proc/self/mountinfo", &table("rw", "ro"));
    let said = disk_reports(&mut m, &mut p, 8..12);
    assert!(said.is_empty(), "{said:?}");
}

#[test]
fn a_check_is_not_answered_no_when_df_of_the_siblings_did_not_run() {
    let d = tmp("probe-hang");
    put(&d, "proc/self/mountinfo", TANK_AND_DATA);
    script(&d.join("zpool"), "printf 'tank\\t100\\t10\\t90\\n'");
    script(
        &d.join("df"),
        "shift; case $1 in /tank/data) exec sleep 60 ;; esac; echo head; echo \"x 100 10 90 10% $1\"",
    );
    let p = prober(&d)
        .with_zpool(d.join("zpool").to_str().unwrap())
        .with_df(d.join("df").to_str().unwrap());
    assert_eq!(p.answer("disk_used_above:/tank:90", T0), None);
}

/// Raidz1 over three disks: a dataset has two thirds of what the pool counts
/// as free, less slop.
fn raidz(p: &Path) -> Result<FsStat, String> {
    let used = if p.ends_with("data") { 1800 } else { 1 };
    Ok(FsStat {
        total: used + 169,
        avail: 169,
        free: 169,
        inodes_free: 10,
    })
}

#[test]
fn a_raidz_dataset_is_said_at_its_real_fill() {
    for table in [
        TANK_AND_DATA,
        "41 1 0:51 / /tank/data rw - zfs tank/data rw\n",
    ] {
        let d = tmp("raidz");
        put(&d, "proc/self/mountinfo", table);
        let mut m = metrics(&d, || Ok("tank\t3000\t2700\t300\n".into())).with_statvfs(raidz);
        let (disks, _) = round(&mut m, 0);
        assert_eq!(disks.len(), 1, "{disks:?}");
        // as `df` has it: 1800 of 1969
        assert!(
            field(&disks[0], "used_pct").starts_with("91.4"),
            "{disks:?}"
        );
    }
}

#[test]
fn a_check_says_yes_when_the_whole_pool_is_out_of_room() {
    let d = tmp("probe-root-quota");
    put(&d, "proc/self/mountinfo", TANK_AND_DATA);
    script(&d.join("zpool"), "printf 'tank\\t1000\\t800\\t200\\n'");
    script(
        &d.join("df"),
        "echo head; shift; for m in \"$@\"; do echo \"x 800 800 0 100% $m\"; done",
    );
    let p = prober(&d)
        .with_zpool(d.join("zpool").to_str().unwrap())
        .with_df(d.join("df").to_str().unwrap());
    for mount in ["/tank", "/tank/data"] {
        assert_eq!(
            p.answer(&format!("disk_used_above:{mount}:90"), T0),
            Some(true)
        );
    }
}

#[test]
fn a_neighbour_df_cannot_read_leaves_the_check_answered() {
    for (readable, want) in [("/tank", Some(true)), ("/tank/data", None)] {
        let d = tmp("probe-unreadable");
        put(&d, "proc/self/mountinfo", TANK_AND_DATA);
        script(&d.join("zpool"), "printf 'tank\\t100\\t10\\t90\\n'");
        script(
            &d.join("df"),
            &format!(
                "echo head; shift; for m in \"$@\"; do [ $m = {readable} ] && echo \"x 100 100 0 100% $m\"; done; exit 1"
            ),
        );
        let p = prober(&d)
            .with_zpool(d.join("zpool").to_str().unwrap())
            .with_df(d.join("df").to_str().unwrap());
        assert_eq!(p.answer("disk_used_above:/tank:90", T0), want);
    }
}

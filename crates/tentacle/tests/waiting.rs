//! FT-1455, FT-1392 and FT-1438: what waits is named, said once, kept as one
//! incident and taken back; a stuck dpkg and a drive tool that does not run
//! are reported. Synthetic packages and drives only.
#![cfg(unix)]

use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::time::Duration;

use kora::engine::{Engine, EngineCfg};
use kora::store::Store;
use kora_core::{Event, Planner, Source};
use tentacle::collectors::Poll;
use tentacle::collectors::packages::{self, AUTO_GRACE_MS, Packages};
use tentacle::collectors::smart::Smart;
use tentacle::pipeline::{Out, Pipeline, Settings};

const T0: i64 = 1_800_000_000_000;
const MIN: i64 = 60_000;
const HOUR: i64 = 60 * MIN;

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("tentacle-waiting-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn put(root: &Path, file: &str, body: &str) {
    let p = root.join(file);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, body).unwrap();
}

fn script(root: &Path, file: &str, body: &str) {
    put(root, file, body);
    std::fs::set_permissions(root.join(file), std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// An apt device whose simulation says what `upgrade.txt` holds.
fn apt_root(name: &str) -> PathBuf {
    let root = tmp(name);
    let say = |f: &str| format!("#!/bin/sh\ncat \"{}\"\n", root.join(f).display());
    script(&root, "usr/bin/apt-get", &say("upgrade.txt"));
    script(&root, "usr/bin/apt-config", &say("periodic.txt"));
    put(&root, "upgrade.txt", "");
    put(&root, "periodic.txt", "");
    put(&root, "var/lib/dpkg/lock", "");
    put(&root, "var/lib/dpkg/lock-frontend", "");
    std::fs::create_dir_all(root.join("var/lib/dpkg/updates")).unwrap();
    put(&root, "proc/locks", "");
    root
}

fn automatic_updates_on(root: &Path) {
    script(root, "usr/bin/unattended-upgrade", "#!/bin/sh\n");
    let wants = root.join("etc/systemd/system/timers.target.wants");
    std::fs::create_dir_all(&wants).unwrap();
    symlink("/nowhere", wants.join("apt-daily-upgrade.timer")).unwrap();
    put(
        root,
        "periodic.txt",
        "APT::Periodic \"\";\nAPT::Periodic::Unattended-Upgrade \"1\";\n",
    );
}

fn security(name: &str, version: &str) -> String {
    format!("Inst {name} [1.0] ({version} Debian-Security:13/stable-security [amd64])\n")
}

fn collector(root: &Path) -> Packages {
    Packages::new(
        root.to_path_buf(),
        root.join("proc"),
        Duration::from_secs(6 * 3600),
    )
    .with_memory(root.join("packages.facts"))
}

fn poll(p: &mut dyn Poll, now: i64) -> Vec<Event> {
    let mut out = Vec::new();
    p.poll("DV-0", now, &mut out).unwrap();
    out
}

/// The standing lines of a poll, as `kind state` and the message.
fn standing(events: &[Event]) -> Vec<(String, String)> {
    events
        .iter()
        .filter_map(|e| {
            let what = format!("{} {}", e.field("standing")?, e.field("state")?);
            Some((what, e.message.clone()))
        })
        .collect()
}

/// A Tentacle's pipeline and Kora behind it.
struct Rig {
    p: Pipeline,
    kora: Engine,
    local: Vec<String>,
}

fn rig(dir: &Path) -> Rig {
    let cfg = EngineCfg {
        ns: "real",
        window_ms: 30 * MIN,
        cross_min_devices: 2,
    };
    std::fs::create_dir_all(dir.join("kora")).unwrap();
    let mut s = Settings::new("DV-0");
    s.warmup_ms = 0;
    Rig {
        p: Pipeline::new(s, T0).unwrap(),
        kora: Engine::open(
            cfg,
            Store::open(&dir.join("kora")).expect("store"),
            Planner::starter().unwrap(),
        ),
        local: Vec::new(),
    }
}

impl Rig {
    fn feed(&mut self, events: Vec<Event>) {
        for e in events {
            let t = e.time_ms;
            for o in self.p.process(e, t) {
                match o {
                    Out::Event(e) => {
                        self.kora.process(&e, t);
                    }
                    Out::WouldHave(w) => self.local.push(w.playbook),
                }
            }
        }
    }

    /// (incidents, open ones, suggestions) of a playbook.
    fn of(&self, playbook: &str) -> (usize, usize, usize) {
        let all: Vec<_> = self
            .kora
            .incidents()
            .filter(|r| r.playbooks.iter().any(|p| p == playbook))
            .collect();
        (
            all.len(),
            all.iter().filter(|r| r.is_open()).count(),
            all.iter().map(|r| r.would_haves.len()).sum(),
        )
    }

    fn title(&self, playbook: &str) -> String {
        let r = self
            .kora
            .incidents()
            .find(|r| r.playbooks.iter().any(|p| p == playbook));
        r.expect("an incident").cause.message.clone()
    }
}

#[test]
fn what_waits_is_named_and_a_changing_list_stays_one_report() {
    let root = apt_root("named");
    let mut c = collector(&root);
    let mut r = rig(&root);
    let other = "Inst pg-editor [1.0] (1.1 Debian:13/stable [amd64])\n";
    let kept = "The following packages have been kept back:\n  pg-kernel\n";
    put(
        &root,
        "upgrade.txt",
        &format!("{kept}{}{other}", security("pg-ssl", "1.1")),
    );
    put(&root, "run/reboot-required", "");
    put(&root, "run/reboot-required.pkgs", "pg-libc\npg-libc\n");
    let first = poll(&mut c, T0);
    let said = standing(&first);
    let of = |k: &str| said.iter().find(|(w, _)| w == k).expect(k).1.clone();
    assert_eq!(
        of("security waiting"),
        "1 security updates pending: pg-ssl. Other updates: 1: pg-editor. Reboot required"
    );
    assert_eq!(
        of("held waiting"),
        "1 packages have been kept back: pg-kernel"
    );
    assert_eq!(
        of("reboot waiting"),
        "*** System restart required *** for: pg-libc"
    );
    r.feed(first);
    for k in ["security_updates_waiting", "held_packages", "reboot_needed"] {
        assert_eq!(r.of(k), (1, 1, 1), "{k}");
    }
    // the next days the list is another one: the same report, new words
    for day in 1..4 {
        let list = security("pg-ssl", "1.1") + &security(&format!("pg-day{day}"), "2");
        put(&root, "upgrade.txt", &format!("{kept}{list}{other}"));
        r.feed(poll(&mut c, T0 + i64::from(day) * 24 * HOUR));
    }
    assert_eq!(r.of("security_updates_waiting"), (1, 1, 1));
    assert!(r.title("security_updates_waiting").contains("pg-day3"));
    let planned = |id: &str| r.local.iter().filter(|p| *p == id).count();
    assert_eq!(planned("security_updates_waiting"), 1, "{:?}", r.local);
    // a restart says nothing again
    let mut c = collector(&root);
    assert!(standing(&poll(&mut c, T0 + 73 * HOUR)).is_empty());
    // all installed and rebooted: each report ends
    put(&root, "upgrade.txt", "");
    std::fs::remove_file(root.join("run/reboot-required")).unwrap();
    let last = poll(&mut c, T0 + 80 * HOUR);
    assert_eq!(standing(&last).len(), 3, "{last:?}");
    r.feed(last);
    for k in ["security_updates_waiting", "held_packages", "reboot_needed"] {
        assert_eq!(r.of(k), (1, 0, 1), "{k}");
    }
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn with_automatic_updates_on_only_what_a_daily_run_left_is_reported() {
    let root = apt_root("auto");
    automatic_updates_on(&root);
    let mut c = collector(&root);
    put(&root, "upgrade.txt", &security("pg-ssl", "1.1"));
    // installed by the next morning, and another one comes: quiet
    assert!(standing(&poll(&mut c, T0)).is_empty());
    for i in 1..5 {
        assert!(standing(&poll(&mut c, T0 + i * 6 * HOUR)).is_empty(), "{i}");
    }
    put(&root, "upgrade.txt", &security("pg-ssl", "1.2"));
    assert!(standing(&poll(&mut c, T0 + 30 * HOUR)).is_empty());
    // the device was off for days: that was no chance to install it
    let mut t = T0 + 200 * HOUR;
    assert!(standing(&poll(&mut c, t)).is_empty());
    let mut said = Vec::new();
    while said.is_empty() && t < T0 + 300 * HOUR {
        t += 6 * HOUR;
        said = standing(&poll(&mut c, t));
    }
    // 7 hours for the gap, then it has to be there for the rest of 36
    assert!(t - (T0 + 200 * HOUR) >= AUTO_GRACE_MS - 14 * HOUR, "{t}");
    assert_eq!(
        said,
        [(
            "security waiting".to_string(),
            "1 security updates pending: pg-ssl (automatic updates have not installed them)"
                .to_string()
        )]
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_dpkg_run_is_not_half_done_and_a_stuck_one_is_said_and_taken_back() {
    let root = apt_root("dpkg");
    let mut c = collector(&root);
    let mut r = rig(&root);
    assert_eq!(c.interval(), packages::QUICK_EVERY);
    put(&root, "var/lib/dpkg/updates/0001", "x");
    let inode = std::fs::metadata(root.join("var/lib/dpkg/lock"))
        .unwrap()
        .ino();
    let held = format!("1: POSIX  ADVISORY  WRITE 812 fd:00:{inode} 0 EOF\n");
    put(&root, "proc/locks", &held);
    // a long run holds the lock: never reported
    for i in 0..10 {
        assert!(standing(&poll(&mut c, T0 + i * 3 * MIN)).is_empty(), "{i}");
    }
    // it died: reported once it has been so for ten minutes
    put(&root, "proc/locks", "");
    let t = T0 + 30 * MIN;
    for i in 0..4 {
        assert!(standing(&poll(&mut c, t + i * 3 * MIN)).is_empty(), "{i}");
    }
    let said = poll(&mut c, t + 12 * MIN);
    assert_eq!(standing(&said)[0].0, "dpkg waiting");
    r.feed(said);
    assert!(standing(&poll(&mut c, t + 15 * MIN)).is_empty());
    assert_eq!(r.of("dpkg_interrupted"), (1, 1, 1));
    std::fs::remove_file(root.join("var/lib/dpkg/updates/0001")).unwrap();
    let done = poll(&mut c, t + 18 * MIN);
    assert_eq!(standing(&done)[0].0, "dpkg cleared");
    r.feed(done);
    assert_eq!(r.of("dpkg_interrupted"), (1, 0, 1));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_drive_tool_that_cannot_open_the_drives_is_said_once_and_taken_back() {
    let dir = tmp("smart");
    let reply = |body: &str| put(&dir, "reply.json", body);
    script(
        &dir,
        "smartctl",
        &format!("#!/bin/sh\ncat \"{}\"\n", dir.join("reply.json").display()),
    );
    reply(
        "{\"smartctl\":{\"exit_status\":2,\"messages\":[{\"string\":\
         \"Smartctl open device: /dev/x failed: Permission denied\"}]},\
         \"device\":{\"name\":\"/dev/x\"}}",
    );
    let tool = dir.join("smartctl").display().to_string();
    let mut s = Smart::new(tool, vec!["/dev/x".into()], Duration::from_secs(60))
        .with_memory(dir.join("smart.json"));
    let mut r = rig(&dir);
    let mut out = Vec::new();
    // once may be chance: the poll fails, and is tried again
    assert!(s.poll("DV-0", T0, &mut out).is_err());
    assert!(out.is_empty());
    let said = poll(&mut s, T0 + 2 * MIN);
    assert_eq!(said.len(), 1, "no sample for a drive nobody read: {said:?}");
    assert!(said[0].message.contains("Permission denied"), "{said:?}");
    assert_eq!(said[0].source, Source::Smart);
    assert!(s.degraded().is_some(), "not stalled, and not plainly fine");
    r.feed(said);
    assert_eq!(r.of("smart_unreadable"), (1, 1, 1));
    assert!(poll(&mut s, T0 + 6 * HOUR).is_empty());
    reply("{\"device\":{\"name\":\"/dev/x\"},\"smart_status\":{\"passed\":true}}");
    let done = poll(&mut s, T0 + 12 * HOUR);
    assert_eq!(standing(&done)[0].0, "smartctl cleared");
    assert!(s.degraded().is_none());
    r.feed(done);
    assert_eq!(r.of("smart_unreadable"), (1, 0, 1));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_drive_tool_that_was_never_installed_stays_quiet() {
    let dir = tmp("nosmart");
    let mut s = Smart::new(
        "pg-no-such-smartctl".into(),
        Vec::new(),
        Duration::from_secs(60),
    )
    .with_memory(dir.join("smart.json"));
    for i in 0..3 {
        let mut out = Vec::new();
        let err = s.poll("DV-0", T0 + i * HOUR, &mut out).unwrap_err();
        assert!(tentacle::collectors::not_present(&err), "{err}");
        assert!(out.is_empty());
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_tools_own_words_are_read() {
    assert_eq!(
        packages::dnf_security_pkgs(
            "FEDORA-2026-ab12 Important/Sec. pg-ssl-libs-1:3.2.1-4.fc41.x86_64\n"
        ),
        [("pg-ssl-libs".to_string(), "1:3.2.1-4.fc41".to_string())]
    );
    assert_eq!(
        packages::pacman_held("pg-linux 6.1-1 -> 6.1-2 [ignored]\npg-a 1 -> 2\n"),
        ["pg-linux"]
    );
    assert_eq!(
        packages::needs_restarting_names("Updated since boot:\n  * kernel\n  * pg-libc\n"),
        ["kernel", "pg-libc"]
    );
    assert!(packages::apt_periodic_on(
        "APT::Periodic::Unattended-Upgrade \"1\";\n"
    ));
    assert!(!packages::apt_periodic_on(
        "APT::Periodic::Unattended-Upgrade \"0\";\n"
    ));
    assert!(!packages::apt_periodic_on(
        "APT::Periodic::Enable \"0\";\nAPT::Periodic::Unattended-Upgrade \"1\";\n"
    ));
    assert!(!packages::apt_periodic_on(""));
    assert!(packages::dnf_applies("[commands]\napply_updates = yes\n"));
    assert!(!packages::dnf_applies(
        "# apply_updates = yes\napply_updates = no\n"
    ));
    let many: Vec<String> = (0..40).map(|i| format!("pg-package-{i:02}")).collect();
    let list = packages::name_list(&many, 40);
    assert_eq!(list, "pg-package-00, pg-package-01 and 38 more");
}

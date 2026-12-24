//! The collectors' parsers, fed synthetic fixtures (tests/fixtures).
//! Nothing here reads the real system.

use std::path::PathBuf;

use kora_core::{Severity, Source};
use tentacle::collectors::{
    docker, journal, kmsg, mac_metrics, mac_power, mac_system, metrics, network, oslog, packages,
    pi, smart, systemd, udev,
};

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

fn read(name: &str) -> Vec<u8> {
    std::fs::read(fixture(name)).unwrap()
}

#[test]
fn journal_lines_parse_and_bad_lines_are_skipped() {
    let text = read("journal.jsonl");
    let entries: Vec<_> = text
        .split(|b| *b == b'\n')
        .filter(|l| !l.is_empty())
        .filter_map(|l| journal::parse_line("DV-0", l))
        .collect();
    assert_eq!(entries.len(), 5, "two junk lines are skipped");

    let ssh = &entries[0];
    assert_eq!(ssh.event.source, Source::Journal);
    assert_eq!(ssh.event.unit.as_deref(), Some("ssh.service"));
    assert_eq!(ssh.event.severity, Severity::Info);
    assert_eq!(ssh.event.time_ms, 1_800_000_000_000);
    assert_eq!(
        ssh.cursor.as_deref(),
        Some("s=0001;i=1;b=boot-a;m=1;t=1;x=1")
    );
    assert!(
        !ssh.event.fields.contains_key("_HOSTNAME"),
        "host name is not kept"
    );
    assert!(
        !ssh.event.fields.values().any(|v| v.contains("0000000000")),
        "machine id is not kept"
    );

    let failed = &entries[1];
    assert_eq!(failed.event.source, Source::Systemd);
    assert_eq!(failed.event.unit.as_deref(), Some("sonarr.service"));
    assert_eq!(failed.event.severity, Severity::Error);

    // A MESSAGE that is not valid UTF-8 arrives as a byte array.
    assert!(entries[2].event.message.starts_with("hi"));
    assert!(entries[2].event.message.contains("there"));

    assert!(entries[3].kernel);
    assert_eq!(entries[3].event.source, Source::Kmsg);

    assert_eq!(entries[4].event.container.as_deref(), Some("sonarr"));
}

#[test]
fn journal_argv_resumes_from_the_cursor() {
    let a = journal::argv("journalctl", None, Some("s=1;i=2"));
    assert!(a.iter().any(|x| x == "--after-cursor=s=1;i=2"));
    assert!(a.iter().any(|x| x == "--output=json"));
    assert!(
        !a.iter().any(|x| x.starts_with("--directory")),
        "the system journal by default"
    );
    let b = journal::argv("journalctl", None, None);
    assert!(b.iter().any(|x| x.starts_with("--since=")));
    assert!(!b.iter().any(|x| x.starts_with("--after-cursor")));
}

// ---------- the HA app profile (FT-821 H2) ----------

fn dist(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("dist")
        .join(name)
}

#[test]
fn journal_argv_reads_a_mounted_directory() {
    let d = std::path::Path::new("/var/log/journal");
    let a = journal::argv("journalctl", Some(d), Some("s=1;i=2"));
    assert!(
        a.iter().any(|x| x == "--directory=/var/log/journal"),
        "{a:?}"
    );
    assert!(a.iter().any(|x| x == "--after-cursor=s=1;i=2"));
    assert!(a.iter().any(|x| x == "--follow"));
    let b = journal::argv("journalctl", Some(d), None);
    assert!(b.iter().any(|x| x == "--directory=/var/log/journal"));
    assert!(b.iter().any(|x| x.starts_with("--since=")));
}

/// The journal collector, run for real against a fake `journalctl` that
/// answers with its own arguments: the directory reaches it, and its
/// lines become events.
#[test]
fn the_journal_collector_reads_the_directory_it_is_given() {
    use std::os::unix::fs::PermissionsExt;
    use std::sync::atomic::{AtomicBool, AtomicU64};
    use std::sync::{Arc, Mutex, mpsc};
    use tentacle::collectors::{Collector, Sink};

    let dir = std::env::temp_dir().join(format!("tentacle-h2-journal-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let host_journal = dir.join("host journal");
    std::fs::create_dir_all(&host_journal).unwrap();
    let fake = dir.join("journalctl");
    std::fs::write(
        &fake,
        "#!/bin/sh\n\
         for a in \"$@\"; do printf '%s\\n' \"$a\"; done > \"$(dirname \"$0\")/args\"\n\
         echo '{\"MESSAGE\":\"synthetic host line\",\"PRIORITY\":\"4\",\"_SYSTEMD_UNIT\":\"example.service\",\"__CURSOR\":\"s=9;i=1\",\"__REALTIME_TIMESTAMP\":\"1000000\"}'\n",
    )
    .unwrap();
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();

    let (tx, rx) = mpsc::sync_channel(16);
    let mut sink = Sink::new(
        "journal",
        "DV-0",
        600,
        tx,
        Arc::new(AtomicBool::new(false)),
        Arc::new(Mutex::default()),
        Arc::new(AtomicU64::new(0)),
    );
    let mut j = journal::Journal::new(
        fake.display().to_string(),
        Some(host_journal.clone()),
        None,
        Arc::new(AtomicBool::new(false)),
    );
    // The fake exits after one line, which the collector reports.
    assert_eq!(j.run(&mut sink).unwrap_err(), "journalctl exited");
    let args = std::fs::read_to_string(dir.join("args")).unwrap();
    let args: Vec<&str> = args.lines().collect();
    let want = format!("--directory={}", host_journal.display());
    assert!(args.contains(&want.as_str()), "{args:?}");
    assert!(args.contains(&"--follow"));
    let raw = rx.try_recv().unwrap();
    assert_eq!(raw.event.message, "synthetic host line");
    assert_eq!(raw.event.unit.as_deref(), Some("example.service"));
    assert_eq!(raw.event.severity, Severity::Warning);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_ha_app_profile_turns_off_what_a_container_cannot_run() {
    use tentacle::config::{Config, Platform};

    // Every collector switched on by hand; the profile still wins.
    let all_on = "device = \"DV-0\"\nplatform = \"ha_app\"\n\
        [collectors.journal]\ndirectory = \"/var/log/journal\"\n\
        [collectors.kmsg]\nenabled = true\n[collectors.udev]\nenabled = true\n\
        [collectors.systemd]\nenabled = true\n[collectors.smart]\nenabled = true\n\
        [collectors.packages]\nenabled = true\n[collectors.docker]\nenabled = true\n\
        [collectors.supervisor]\nenabled = true\n";
    let c = Config::parse(all_on).unwrap();
    assert_eq!(c.platform, Platform::HaApp);
    let k = &c.collectors;
    for (name, on) in [
        ("kmsg", k.kmsg.enabled),
        ("udev", k.udev.enabled),
        ("systemd", k.systemd.enabled),
        ("smart", k.smart.enabled),
        ("packages", k.packages.enabled),
        ("docker", k.docker.enabled),
    ] {
        assert!(!on, "{name} must be off in an HA app");
        assert!(Platform::HaApp.off().contains(&name));
    }
    // The six above, and the Mac-only unified log.
    assert_eq!(
        Platform::HaApp.off(),
        [
            "kmsg",
            "udev",
            "systemd",
            "docker",
            "smart",
            "packages",
            "oslog",
            "mac_metrics",
            "mac_power",
            "mac_system"
        ]
    );
    // What does work in a container stays as configured.
    assert!(k.journal.enabled && k.metrics.enabled && k.network.enabled && k.supervisor.enabled);
    assert_eq!(
        k.journal.directory.as_deref(),
        Some(std::path::Path::new("/var/log/journal"))
    );

    // The default platform changes nothing.
    let c = Config::parse("device = \"DV-0\"").unwrap();
    assert_eq!(c.platform, Platform::Linux);
    assert_eq!(
        Platform::Linux.off(),
        tentacle::config::MAC_ONLY,
        "only the Mac collectors"
    );
    assert!(c.collectors.kmsg.enabled && c.collectors.smart.enabled);
    assert!(c.collectors.journal.directory.is_none());

    // A typo in the platform, or a relative directory, is refused.
    assert!(Config::parse("device = \"DV-0\"\nplatform = \"ha-app\"").is_err());
    assert!(
        Config::parse("device = \"DV-0\"\n[collectors.journal]\ndirectory = \"var/log/journal\"")
            .is_err()
    );
}

#[test]
fn the_macos_profile_turns_off_every_linux_collector() {
    use tentacle::config::{Act, Config, Platform};

    // Every Linux collector switched on by hand; the profile still wins.
    let all_on = "device = \"DV-0\"\nplatform = \"macos\"\n\
        [collectors.kmsg]\nenabled = true\n[collectors.journal]\nenabled = true\n\
        [collectors.udev]\nenabled = true\n[collectors.systemd]\nenabled = true\n\
        [collectors.smart]\nenabled = true\n[collectors.metrics]\nenabled = true\n\
        [collectors.packages]\nenabled = true\n[collectors.pi]\nenabled = true\n\
        [collectors.network]\nenabled = true\n[collectors.docker]\nenabled = true\n\
        [collectors.supervisor]\nenabled = true\n\
        [collectors.apps]\nenabled = true\n";
    let c = Config::parse(all_on).unwrap();
    assert_eq!(c.platform, Platform::Macos);
    assert_eq!(c.act, Act::Disabled);
    let k = &c.collectors;
    let linux = [
        ("kmsg", k.kmsg.enabled),
        ("journal", k.journal.enabled),
        ("udev", k.udev.enabled),
        ("systemd", k.systemd.enabled),
        ("smart", k.smart.enabled),
        ("metrics", k.metrics.enabled),
        ("packages", k.packages.enabled),
        ("pi", k.pi.enabled),
        ("network", k.network.enabled),
        ("docker", k.docker.enabled),
        ("supervisor", k.supervisor.enabled),
    ];
    for (name, on) in linux {
        assert!(!on, "{name} must be off on a Mac");
        assert!(Platform::Macos.off().contains(&name));
    }
    assert_eq!(Platform::Macos.off().len(), linux.len());
    // The app checks are plain HTTP, and the unified log is the Mac's own:
    // they stay as configured.
    assert!(k.apps.enabled && k.oslog.enabled && k.mac_metrics.enabled && k.mac_power.enabled);
    assert!(k.mac_system.enabled);

    // A Mac never lets orders reach tentacle-act.
    assert!(
        Config::parse("device = \"DV-0\"\nplatform = \"macos\"\nact = \"enabled\"")
            .unwrap_err()
            .contains("refused on macOS")
    );

    // Which platform runs where.
    assert!(Platform::Macos.runs_on("macos"));
    assert!(!Platform::Macos.runs_on("linux"));
    assert!(Platform::Linux.runs_on("linux") && Platform::HaApp.runs_on("linux"));
    assert!(!Platform::Linux.runs_on("macos") && !Platform::HaApp.runs_on("macos"));
    assert!(!Platform::Linux.runs_on("windows"));
    assert_eq!(Platform::Macos.as_str(), "macos");
    let native = Platform::native();
    assert_eq!(native == Platform::Macos, cfg!(target_os = "macos"));
    assert!(native.runs_on(std::env::consts::OS) || !tentacle::SUPPORTED_OS);
}

#[test]
fn the_example_configs_parse_with_the_supervisor_section() {
    use tentacle::config::{Config, Platform};

    let c = Config::load(&dist("tentacle.example.toml")).unwrap();
    assert_eq!(c.platform, Platform::Linux);
    assert!(!c.collectors.supervisor.enabled, "off outside an HA app");
    assert_eq!(c.collectors.supervisor.token_env, "SUPERVISOR_TOKEN");
    let text = std::fs::read_to_string(dist("tentacle.example.toml")).unwrap();
    assert!(text.contains("[collectors.supervisor]"));

    let c = Config::load(&dist("ha-app/tentacle.ha-app.toml")).unwrap();
    assert_eq!(c.platform, Platform::HaApp);
    let k = &c.collectors;
    assert!(k.supervisor.enabled);
    assert_eq!(k.supervisor.token_env, "SUPERVISOR_TOKEN");
    assert_eq!(k.supervisor.interval_s, Some(300));
    assert_eq!(
        k.journal.directory.as_deref(),
        Some(std::path::Path::new("/var/log/journal"))
    );
    assert!(!k.kmsg.enabled && !k.udev.enabled && !k.systemd.enabled);
    assert!(!k.smart.enabled && !k.packages.enabled && !k.docker.enabled);
    assert!(c.state_dir.starts_with("/data") && c.log_dir.starts_with("/data"));
}

#[test]
fn kmsg_records_parse_with_continuations() {
    let recs = kmsg::split_records(&read("kmsg.txt"));
    let parsed: Vec<_> = recs
        .iter()
        .filter_map(|r| kmsg::parse_record("DV-0", r, 1_000_000))
        .collect();
    assert_eq!(parsed.len(), 4, "the garbage line is skipped");
    let usb = &parsed[0];
    assert_eq!(usb.seq, 1001);
    assert_eq!(usb.event.source, Source::Kmsg);
    assert_eq!(usb.event.severity, Severity::Info);
    assert_eq!(usb.event.time_ms, 1_000_000 + 5000);
    assert_eq!(
        usb.event.fields.get("subsystem").map(String::as_str),
        Some("usb")
    );
    assert_eq!(parsed[1].event.severity, Severity::Error);
    assert!(
        parsed[1]
            .event
            .message
            .starts_with("Out of memory: Killed process")
    );
    // Facility 1 (user space) with an escape: unescaped, controls removed later.
    assert_eq!(parsed[3].seq, 1004);
}

#[test]
fn kmsg_unescape() {
    assert_eq!(kmsg::unescape("a\\x20b\\x5c"), "a b\\");
    assert_eq!(kmsg::unescape("bad \\xZZ"), "bad \\xZZ");
}

#[test]
fn uevents_parse_and_filter() {
    let buf = b"add@/devices/pci0000:00/usb1/1-2/1-2:1.0/host6/target6:0:0/6:0:0:0/block/sdc\0ACTION=add\0DEVPATH=/devices/x/block/sdc\0SUBSYSTEM=block\0DEVNAME=sdc\0DEVTYPE=disk\0SEQNUM=4242\0ID_SERIAL=SERIAL-MUST-NOT-LEAK\0";
    let u = udev::parse(buf).unwrap();
    assert_eq!(u.action, "add");
    let e = udev::to_event("DV-0", &u, &["block".to_string()], 5).unwrap();
    assert_eq!(e.source, Source::Udev);
    assert!(e.message.starts_with("udev add block sdc"));
    assert!(
        !e.fields.values().any(|v| v.contains("SERIAL")),
        "serials are not kept"
    );
    assert!(
        udev::to_event("DV-0", &u, &["net".to_string()], 5).is_none(),
        "other subsystems are filtered"
    );
    assert!(udev::parse(b"libudev\0\xfe\xed").is_none());
    assert!(udev::parse(b"").is_none());
}

#[test]
fn systemd_list_show_and_restart_loop() {
    let units = systemd::parse_list(&read("systemctl-list.json")).unwrap();
    assert_eq!(
        units,
        vec!["jellyfin.service".to_string(), "sonarr.service".to_string()]
    );
    assert!(!systemd::unit_name_ok("-bad name"));
    assert!(!systemd::unit_name_ok("x.service; rm -rf /"));

    let show = systemd::parse_show(&String::from_utf8(read("systemctl-show.txt")).unwrap());
    assert_eq!(show.len(), 2);
    assert_eq!(show[1].active, "failed");
    assert_eq!(show[1].restarts, 5);

    let mut t = systemd::Tracker::new();
    let mut out = Vec::new();
    let mut base = show.clone();
    base[1].active = "active".into();
    base[1].result = "success".into();
    base[1].restarts = 0;
    t.update("DV-0", 0, &base, 3, 600_000, &mut out);
    out.clear();
    t.update("DV-0", 60_000, &show, 3, 600_000, &mut out);
    let msgs: Vec<&str> = out.iter().map(|e| e.message.as_str()).collect();
    assert!(
        msgs.iter()
            .any(|m| m.contains("Failed with result 'exit-code'")),
        "{msgs:?}"
    );
    assert!(
        msgs.iter()
            .any(|m| m.starts_with("restart loop: 5 restarts")),
        "{msgs:?}"
    );
    assert!(
        out.iter()
            .all(|e| e.unit.as_deref() == Some("sonarr.service"))
    );
}

#[test]
fn docker_head_chunks_and_events() {
    let h = docker::parse_head(
        b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nTransfer-Encoding: chunked",
    )
    .unwrap();
    assert!(h.chunked);
    assert_eq!(h.status, 200);
    assert!(docker::parse_head(b"SSH-2.0-x").is_err());

    let body = read("docker-events.jsonl");
    // Chunk the body in uneven pieces, then feed the decoder byte by byte.
    let mut wire = Vec::new();
    for part in body.chunks(97) {
        wire.extend_from_slice(format!("{:x}\r\n", part.len()).as_bytes());
        wire.extend_from_slice(part);
        wire.extend_from_slice(b"\r\n");
    }
    wire.extend_from_slice(b"0\r\n\r\n");
    let mut dec = docker::Chunked::default();
    let mut out = Vec::new();
    for b in &wire {
        dec.feed(std::slice::from_ref(b), &mut out).unwrap();
    }
    assert!(dec.done);
    assert_eq!(out, body);

    let mut lines = docker::Lines::default();
    let mut events = Vec::new();
    lines.feed(&out, 64 * 1024, |l| {
        if let Some(e) = docker::parse_event("DV-0", l) {
            events.push(e);
        }
    });
    assert_eq!(events.len(), 3, "the network event is skipped");
    assert_eq!(events[0].message, "container die sonarr (exit 137)");
    assert_eq!(events[0].container.as_deref(), Some("sonarr"));
    assert_eq!(events[0].source, Source::Docker);
    assert!(
        events[1]
            .message
            .starts_with("container health_status: unhealthy")
    );
    assert_eq!(events[2].container.as_deref(), Some("radarr"));
}

#[test]
fn docker_chunk_size_is_capped() {
    let mut dec = docker::Chunked::default();
    let mut out = Vec::new();
    assert!(dec.feed(b"fffffffff\r\n", &mut out).is_err());
}

#[test]
fn smart_reports_and_changes() {
    let a = smart::parse_report(&read("smart-ata-1.json")).unwrap();
    assert_eq!(a.device, "/dev/sda");
    assert_eq!(a.passed, Some(true));
    assert_eq!(a.temp_c, Some(38));
    let b = smart::parse_report(&read("smart-ata-2.json")).unwrap();
    let ev = smart::events("DV-0", 10, &b, Some(&a));
    let all = serde_json::to_string(&ev).unwrap();
    assert!(
        !all.contains("SERIAL-MUST-NOT-LEAK"),
        "serial numbers never leave"
    );
    assert!(
        ev.iter().any(|e| e
            .message
            .contains("SMART Prefailure Attribute: 5 Reallocated_Sector_Ct changed from 0 to 8")),
        "{:?}",
        ev.iter().map(|e| &e.message).collect::<Vec<_>>()
    );
    // No change, no change events.
    let same = smart::events("DV-0", 10, &a, Some(&a));
    assert!(!same.iter().any(|e| e.message.contains("changed from")));

    let n = smart::parse_report(&read("smart-nvme.json")).unwrap();
    let ev = smart::events("DV-0", 10, &n, None);
    assert!(ev.iter().any(|e| e.severity == Severity::Critical));

    let scan = smart::parse_scan(&read("smart-scan.json")).unwrap();
    let names: Vec<&str> = scan.iter().map(|(d, _)| d.as_str()).collect();
    assert!(names.contains(&"/dev/sda"));
    assert!(!names.iter().any(|d| d.contains("..")), "{names:?}");
    assert!(smart::parse_report(b"not json").is_err());
}

#[test]
fn proc_and_sys_metrics() {
    let root = fixture("proc");
    let (some, full) =
        metrics::parse_psi(&std::fs::read_to_string(root.join("pressure/io")).unwrap());
    assert_eq!(some.unwrap().avg60, 12.5);
    assert_eq!(full.unwrap().avg60, 6.0);
    let mem = metrics::parse_meminfo(&std::fs::read_to_string(root.join("meminfo")).unwrap());
    assert_eq!(mem.get("MemAvailable"), Some(&2_000_000));
    assert_eq!(
        metrics::parse_loadavg(&std::fs::read_to_string(root.join("loadavg")).unwrap()),
        Some((0.52, 0.48, 0.40))
    );
    let mounts = metrics::parse_mounts(&std::fs::read_to_string(root.join("self/mounts")).unwrap());
    let targets: Vec<&str> = mounts.iter().map(|m| m.target.as_str()).collect();
    assert_eq!(
        targets,
        vec!["/", "/mnt/media drive"],
        "proc, tmpfs, nfs and the bind mount are skipped"
    );

    let hw = metrics::read_hwmon(&fixture("sys"));
    assert_eq!(hw.len(), 2);
    assert!(hw.values().any(|v| (*v - 91.0).abs() < 0.01));

    let mut m = metrics::Metrics::new(
        root,
        fixture("sys"),
        std::time::Duration::from_secs(60),
        std::time::Duration::from_secs(300),
        85.0,
    );
    let e = m.system_sample("DV-0", 1);
    assert_eq!(e.fields.get("sample").map(String::as_str), Some("metrics"));
    assert_eq!(e.fields.get("mem_used_pct").map(String::as_str), Some("75"));

    // Disk samples every 5 minutes, not every poll (FT-838). The fixture's
    // "/" is statted on the machine running the test, so it always exists.
    use tentacle::collectors::Poll;
    let disk_samples = |m: &mut metrics::Metrics, t: i64| {
        let mut out = Vec::new();
        m.poll("DV-0", t, &mut out).unwrap();
        assert!(
            out.iter()
                .any(|e| e.fields.get("sample").map(String::as_str) == Some("metrics")),
            "the system sample goes out on every poll"
        );
        out.iter()
            .filter(|e| e.fields.get("sample").map(String::as_str) == Some("disk"))
            .count()
    };
    assert_eq!(disk_samples(&mut m, 1_000), 1, "the first poll samples");
    assert_eq!(disk_samples(&mut m, 61_000), 0);
    assert_eq!(disk_samples(&mut m, 241_000), 0);
    assert_eq!(disk_samples(&mut m, 301_000), 1, "five minutes later");
}

#[test]
fn apt_simulation_counts() {
    let p = packages::parse_apt(&String::from_utf8(read("apt-upgrade.txt")).unwrap());
    assert_eq!(p.updates, 3);
    assert_eq!(p.security, 2);
    assert_eq!(p.kept_back, 2);
    assert_eq!(p.problems.len(), 1);
    let ev = packages::events("DV-0", 1, packages::Manager::Apt, &p, true, true);
    let msgs: Vec<&str> = ev.iter().map(|e| e.message.as_str()).collect();
    assert!(msgs.contains(&"2 security updates pending"));
    assert!(msgs.contains(&"2 packages have been kept back"));
    assert!(msgs.contains(&"*** System restart required ***"));
    assert!(msgs.iter().any(|m| m.starts_with("dpkg was interrupted")));

    assert_eq!(packages::parse_pacman("a 1 -> 2\nb 3 -> 4\n"), 2);
}

#[test]
fn network_route_and_chrony() {
    let gw = network::parse_route(&std::fs::read_to_string(fixture("proc/net/route")).unwrap());
    assert_eq!(gw, Some("192.0.2.1".parse().unwrap()));
    assert_eq!(network::parse_route("Iface\tDestination\n"), None);
    let chrony = "A1B2C3D4,203.0.113.7,3,1800000000.0,0.001234567,-0.000001,0.000010,1.0,0.0,0.0,0.1,0.01,0.001,1.0,Normal\n";
    let off = network::parse_chrony(chrony).unwrap();
    assert!((off - 0.001_234_567).abs() < 1e-9, "{off}");
}

#[test]
fn clock_sync_needs_no_timedatectl_when_the_kernel_or_timesyncd_answers() {
    let dir = std::env::temp_dir().join(format!("tentacle-timesync-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let flag = dir.join("synchronized");
    let _ = std::fs::remove_file(&flag);
    let mut n = network::Network::new(
        fixture("proc"),
        std::time::Duration::from_secs(120),
        vec![],
        vec![],
        1000,
    )
    .with_timesync_flag(flag.clone());
    assert_eq!(
        n.clock_synced(1, Some(false)),
        Some(false),
        "the kernel wins"
    );
    assert_eq!(n.clock_synced(1, Some(true)), Some(true));
    std::fs::write(&flag, b"").unwrap();
    assert_eq!(n.clock_synced(1, None), Some(true), "timesyncd's flag file");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn jellyfin_sessions() {
    let (sessions, playing) = tentacle::collectors::apps::parse_sessions(
        &String::from_utf8(read("jellyfin-sessions.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(sessions, 3);
    assert_eq!(playing, 1);
    assert!(tentacle::collectors::apps::parse_sessions("{}").is_err());
}

fn pi_events(words: &[u32]) -> Vec<kora_core::Event> {
    let mut t = pi::Tracker::new();
    let mut out = Vec::new();
    for (i, w) in words.iter().enumerate() {
        t.update("DV-0", i as i64 * 60_000, pi::Throttled(*w), &mut out);
    }
    out
}

fn field<'a>(e: &'a kora_core::Event, k: &str) -> &'a str {
    e.fields.get(k).map_or("", String::as_str)
}

#[test]
fn get_throttled_words_parse() {
    assert_eq!(pi::Throttled::parse("0x0\n"), Some(pi::Throttled(0)));
    assert_eq!(
        pi::Throttled::parse("50005\n"),
        Some(pi::Throttled(0x50005))
    );
    assert_eq!(
        pi::Throttled::parse("0x50000"),
        Some(pi::Throttled(0x50000))
    );
    assert_eq!(pi::Throttled::parse(""), None);
    assert_eq!(pi::Throttled::parse("junk"), None);
    assert_eq!(pi::Throttled::parse("123456789"), None);
    assert_eq!(pi::names(0x5), vec!["under-voltage", "throttled"]);
    assert_eq!(pi::Throttled(0x50005).hex(), "0x50005");
}

#[test]
fn get_throttled_zero_says_nothing() {
    assert!(pi_events(&[0, 0, 0]).is_empty());
}

#[test]
fn get_throttled_now_warns_once_then_clears() {
    let ev = pi_events(&[0x50005, 0x50005, 0x50000]);
    assert_eq!(ev.len(), 2, "{ev:?}");
    let now = &ev[0];
    assert_eq!(now.source, Source::Metrics);
    assert_eq!(now.severity, Severity::Warning);
    assert_eq!(field(now, "pi"), "get_throttled");
    assert_eq!(field(now, "state"), "now");
    assert_eq!(field(now, "throttled"), "0x50005");
    assert_eq!(field(now, "now"), "under-voltage,throttled");
    assert_eq!(field(now, "undervoltage"), "yes");
    assert!(now.message.contains("under-voltage, throttled now"));
    // Clearing is a notice; the since-boot bits were already reported.
    let cleared = &ev[1];
    assert_eq!(cleared.severity, Severity::Notice);
    assert_eq!(field(cleared, "state"), "cleared");
}

#[test]
fn get_throttled_since_boot_warns_once() {
    let ev = pi_events(&[0x50000, 0x50000]);
    assert_eq!(ev.len(), 1, "{ev:?}");
    assert_eq!(ev[0].severity, Severity::Warning);
    assert_eq!(field(&ev[0], "state"), "since_boot");
    assert_eq!(field(&ev[0], "since_boot"), "under-voltage,throttled");
    assert_eq!(field(&ev[0], "now"), "");
    // A new since-boot flag (the soft temperature limit) is reported alone.
    let ev = pi_events(&[0x50000, 0x80000 | 0x50000]);
    assert_eq!(ev.len(), 2);
    assert!(ev[1].message.contains("soft temperature limit since boot"));
    assert!(!ev[1].message.contains("under-voltage"));
}

#[test]
fn get_throttled_reminds_while_it_lasts() {
    let mut t = pi::Tracker::new();
    let mut out = Vec::new();
    t.update("DV-0", 0, pi::Throttled(0x1), &mut out);
    t.update("DV-0", 60_000, pi::Throttled(0x1), &mut out);
    t.update("DV-0", pi::REMIND_MS, pi::Throttled(0x1), &mut out);
    assert_eq!(out.len(), 2);
}

#[test]
fn the_pi_collector_reads_the_fixture_and_idles_elsewhere() {
    let sys = fixture("pi-sys");
    let found = pi::find(&sys).expect("found under the known path");
    assert!(found.ends_with("soc:firmware/get_throttled"));
    let mut c = pi::Pi::new(sys, std::time::Duration::from_secs(60));
    let mut out = Vec::new();
    assert_eq!(c.poll_once("DV-0", 1, &mut out), Ok(true));
    assert_eq!(out.len(), 1);
    assert_eq!(field(&out[0], "throttled"), "0x50005");

    // Not a Pi: the hwmon-only fixture has no get_throttled.
    let mut c = pi::Pi::new(fixture("sys"), std::time::Duration::from_secs(60));
    let mut out = Vec::new();
    assert_eq!(c.poll_once("DV-0", 1, &mut out), Ok(false));
    assert!(out.is_empty());
}

#[test]
fn the_pi_collector_finds_a_firmware_node_by_scanning() {
    let root = std::env::temp_dir().join(format!("tentacle-pi-scan-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let dir = root.join("devices/platform/example-bus/example-bus:firmware");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::create_dir_all(root.join("devices/platform/other")).unwrap();
    std::fs::write(dir.join("get_throttled"), "0\n").unwrap();
    assert_eq!(pi::find(&root), Some(dir.join("get_throttled")));
    std::fs::write(dir.join("get_throttled"), "not hex").unwrap();
    let mut c = pi::Pi::new(root.clone(), std::time::Duration::from_secs(60));
    let mut out = Vec::new();
    assert!(c.poll_once("DV-0", 1, &mut out).is_err());
    let _ = std::fs::remove_dir_all(&root);
}

fn pi_scratch(name: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("tentacle-pi-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    root
}

#[cfg(unix)]
#[test]
fn the_pi_scan_never_follows_symlinks() {
    use std::os::unix::fs::symlink;
    let root = pi_scratch("links");
    let elsewhere = root.join("elsewhere");
    std::fs::create_dir_all(elsewhere.join("x:firmware")).unwrap();
    std::fs::write(elsewhere.join("get_throttled"), "0\n").unwrap();
    std::fs::write(elsewhere.join("x:firmware/get_throttled"), "0\n").unwrap();
    // The known place, a platform dir and a firmware dir: all symlinks.
    let known = root.join("devices/platform/soc/soc:firmware");
    std::fs::create_dir_all(&known).unwrap();
    symlink(elsewhere.join("get_throttled"), known.join("get_throttled")).unwrap();
    symlink(&elsewhere, root.join("devices/platform/linked-bus")).unwrap();
    std::fs::create_dir_all(root.join("devices/platform/real-bus")).unwrap();
    symlink(
        elsewhere.join("x:firmware"),
        root.join("devices/platform/real-bus/y:firmware"),
    )
    .unwrap();
    assert_eq!(pi::find(&root), None);
    // A real file is still found.
    std::fs::remove_file(known.join("get_throttled")).unwrap();
    std::fs::write(known.join("get_throttled"), "0\n").unwrap();
    assert_eq!(pi::find(&root), Some(known.join("get_throttled")));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn the_pi_scan_counts_every_entry_before_filtering() {
    let root = pi_scratch("budget");
    let bus = root.join("devices/platform/example-bus");
    std::fs::create_dir_all(bus.join("example-bus:firmware")).unwrap();
    std::fs::write(bus.join("example-bus:firmware/get_throttled"), "0\n").unwrap();
    for i in 0..3 {
        std::fs::write(bus.join(format!("junk-{i}")), "").unwrap();
    }
    let want = bus.join("example-bus:firmware/get_throttled");
    // The one platform entry uses the whole budget: nothing is read below.
    assert_eq!(pi::find_within(&root, 1), None);
    assert_eq!(pi::find_within(&root, 0), None);
    // 1 platform entry + 4 bus entries.
    assert_eq!(pi::find_within(&root, 5), Some(want.clone()));
    assert_eq!(pi::find(&root), Some(want));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn the_pi_collector_keeps_the_path_and_backs_off_after_read_errors() {
    let root = pi_scratch("backoff");
    let dir = root.join("devices/platform/soc/soc:firmware");
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("get_throttled");
    std::fs::write(&file, "not hex").unwrap();
    let minute = std::time::Duration::from_secs(60);
    let mut c = pi::Pi::new(root.clone(), minute);
    assert_eq!(c.wait(), minute);
    let mut out = Vec::new();
    assert!(c.poll_once("DV-0", 1, &mut out).is_err());
    assert_eq!(c.path(), Some(file.as_path()), "the path is kept");
    assert_eq!(c.wait(), minute * 2);
    assert!(c.poll_once("DV-0", 2, &mut out).is_err());
    assert_eq!(c.wait(), minute * 4);
    for i in 0..20 {
        assert!(c.poll_once("DV-0", 3 + i, &mut out).is_err());
    }
    assert_eq!(c.wait(), pi::IDLE_RECHECK, "the back-off is capped");
    assert_eq!(c.path(), Some(file.as_path()));
    // A good read resets it.
    std::fs::write(&file, "0x0\n").unwrap();
    assert_eq!(c.poll_once("DV-0", 30, &mut out), Ok(true));
    assert_eq!(c.wait(), minute);
    // A file that is gone is looked for again (at the backed-off pace).
    std::fs::remove_file(&file).unwrap();
    assert!(c.poll_once("DV-0", 31, &mut out).is_err());
    assert_eq!(c.path(), None);
    assert_eq!(c.wait(), minute * 2);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn every_collector_has_a_platform_decision() {
    use tentacle::config::{Collectors, MAC_ALLOWED, MAC_ONLY, Platform};

    // switches() names every collector (its destructuring has no `..`, so
    // a new field fails to compile until it is listed), in NAMES order.
    let mut c = Collectors::default();
    let names: Vec<&str> = c.switches().iter().map(|(n, _)| *n).collect();
    assert_eq!(names, Collectors::NAMES);
    let mut sorted = names.clone();
    sorted.sort_unstable();
    sorted.dedup();
    assert_eq!(sorted.len(), names.len(), "names are unique");

    // A Mac is an allow-list; every listed name is a real collector.
    for n in MAC_ALLOWED.iter().chain(MAC_ONLY) {
        assert!(Collectors::NAMES.contains(n), "{n}");
    }
    for n in Collectors::NAMES {
        assert_eq!(Platform::Macos.allows(n), MAC_ALLOWED.contains(&n), "{n}");
        // The Mac-only collectors never run on Linux or in an HA app.
        if MAC_ONLY.contains(&n) {
            assert!(
                !Platform::Linux.allows(n) && !Platform::HaApp.allows(n),
                "{n}"
            );
        }
    }
    // A name that is not a collector runs nowhere on a Mac.
    assert!(!Platform::Macos.allows("not_a_collector"));
}

#[test]
fn the_unified_log_ndjson_parses() {
    let text = read("oslog.ndjson");
    let events: Vec<_> = text
        .split(|&b| b == b'\n')
        .filter_map(|l| oslog::parse_line("DV-0", l))
        .collect();
    // The header, the empty message, the activity event and the cut line
    // are skipped.
    assert_eq!(events.len(), 3);
    for e in &events {
        assert_eq!(e.source, Source::Journal);
        assert_eq!(e.fields.get("os").map(String::as_str), Some("macos"));
    }
    let k = &events[0];
    assert_eq!(k.severity, Severity::Error, "a fault");
    assert_eq!(k.message, "example: disk0s2 I/O error on read");
    assert_eq!(
        k.fields.get("identifier").map(String::as_str),
        Some("kernel")
    );
    assert_eq!(k.fields.get("pid").map(String::as_str), Some("0"));
    assert_eq!(k.fields.get("level").map(String::as_str), Some("Fault"));
    // 2026-12-16 10:19:02.976 UTC
    assert_eq!(k.time_ms, 1_797_416_342_976);
    let l = &events[1];
    assert_eq!(l.severity, Severity::Warning, "an error");
    assert_eq!(
        l.fields.get("identifier").map(String::as_str),
        Some("launchd")
    );
    assert_eq!(
        l.fields.get("subsystem").map(String::as_str),
        Some("com.apple.xpc.launchd")
    );
    assert_eq!(l.time_ms, 1_797_415_200_500);
    let p = &events[2];
    assert_eq!(p.severity, Severity::Notice);
    assert_eq!(
        p.fields.get("identifier").map(String::as_str),
        Some("exampled")
    );
    assert_eq!(p.time_ms, 1_797_415_201_000);
}

#[test]
fn unified_log_times_and_the_root_job_argv() {
    assert_eq!(
        oslog::parse_time("1970-01-01 00:00:00.000000+0000"),
        Some(0)
    );
    assert_eq!(oslog::parse_time("1970-01-01 01:00:00+0100"), Some(0));
    assert_eq!(
        oslog::parse_time("2000-03-01 00:00:00.25-0000"),
        Some(951_868_800_250)
    );
    assert_eq!(
        oslog::parse_time("2024-02-29 23:59:60.999+0000"),
        Some(1_709_251_200_999),
        "a leap day and a leap second"
    );
    assert!(oslog::parse_time("9999-12-31 23:59:59-2359").is_some());
    for bad in [
        "",
        "2026-12-16",
        "2026-13-01 00:00:00+0000",
        "2026-12-16 25:00:00+0000",
        "2026-12-16 00:00:00",
        "2026-12-16 00:00:00.x+0000",
        "2026-12-16 00:00:00*0000",
        // A huge, negative or out-of-range part is refused, never a panic.
        "99999999999999999999-01-01 00:00:00+0000",
        "9223372036854775807-01-01 00:00:00+0000",
        "-2026-12-16 00:00:00+0000",
        "2026-12-16 -1:00:00+0000",
        "2026-12-16 +1:00:00+0000",
        "2026-12-16 00:-1:00+0000",
        "2026-12-16 00:00:61+0000",
        "2026-02-30 00:00:00+0000",
        "2026-12-16 00:00:00+9999",
        "2026-12-16 00:00:00.1234567890+0000",
        "2026-12-16 00:00:00.000-+0000",
    ] {
        assert_eq!(oslog::parse_time(bad), None, "{bad}");
    }
    let a = oslog::argv(oslog::PREDICATE);
    assert_eq!(a[0], "/usr/bin/log");
    assert_eq!(
        &a[1..7],
        [
            "stream",
            "--style",
            "ndjson",
            "--level",
            "default",
            "--predicate"
        ]
    );
    assert_eq!(a[7], oslog::PREDICATE);
    assert_eq!(a.len(), 8);
}

fn tail_dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("tentacle-oslog-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn append(p: &std::path::Path, b: &[u8]) {
    use std::io::Write;
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(p)
        .unwrap()
        .write_all(b)
        .unwrap();
}

#[test]
fn the_unified_log_tailer_reads_by_offset_and_never_rereads() {
    let d = tail_dir("offset");
    let f = d.join("oslog.ndjson");
    let cur = d.join("oslog.cursor");
    let mut t = oslog::Tailer::new(f.clone(), Some(cur.clone()));
    // No file yet: missing, nothing read.
    assert!(t.pass().unwrap().missing);

    append(&f, b"one\ntwo\n");
    let p = t.pass().unwrap();
    assert_eq!(p.lines, [b"one".to_vec(), b"two".to_vec()]);
    assert_eq!(p.skipped, 0);
    assert_eq!(std::fs::metadata(&f).unwrap().len(), 8, "never truncated");
    // Nothing new: nothing read again.
    assert!(t.pass().unwrap().lines.is_empty());
    append(&f, b"three\n");
    assert_eq!(t.pass().unwrap().lines, [b"three".to_vec()]);

    // A partial last line waits for its end.
    append(&f, b"fo");
    assert!(t.pass().unwrap().lines.is_empty());
    append(&f, b"ur\nfive\n");
    assert_eq!(
        t.pass().unwrap().lines,
        [b"four".to_vec(), b"five".to_vec()]
    );

    // A restart resumes at the saved offset: nothing again, only what is new.
    t.commit();
    drop(t);
    append(&f, b"six\n");
    let mut t = oslog::Tailer::new(f.clone(), Some(cur.clone()));
    assert_eq!(t.pass().unwrap().lines, [b"six".to_vec()]);
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn the_unified_log_tailer_restarts_mid_line_and_after_a_shrink() {
    let d = tail_dir("midline");
    let f = d.join("oslog.ndjson");
    let cur = d.join("oslog.cursor");
    let mut t = oslog::Tailer::new(f.clone(), Some(cur.clone()));
    append(&f, b"one\ntw");
    assert_eq!(t.pass().unwrap().lines, [b"one".to_vec()]);
    // Saved at the start of the cut line, not at the end of the read.
    t.commit();
    let saved = std::fs::read_to_string(&cur).unwrap();
    assert!(saved.trim_end().ends_with(" 4"), "{saved}");
    drop(t);
    // The restart reads the cut line whole, once.
    append(&f, b"o\nthree\n");
    let mut t = oslog::Tailer::new(f.clone(), Some(cur.clone()));
    assert_eq!(
        t.pass().unwrap().lines,
        [b"two".to_vec(), b"three".to_vec()]
    );
    // Not committed: a restart now reads those two again (the lines were
    // never handed on), never fewer.
    drop(t);
    let mut t = oslog::Tailer::new(f.clone(), Some(cur.clone()));
    assert_eq!(t.pass().unwrap().lines.len(), 2);
    t.commit();

    // The file shrinks (cut in place): reading starts again at 0.
    std::fs::write(&f, b"new\n").unwrap();
    let p = t.pass().unwrap();
    assert_eq!(p.lines, [b"new".to_vec()]);
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn the_unified_log_tailer_reads_in_chunks() {
    let d = tail_dir("chunk");
    let f = d.join("oslog.ndjson");
    let mut t = oslog::Tailer::new(f.clone(), None);
    // Three chunks' worth of 100-byte lines.
    let line = [b'x'; 99];
    let n = 3 * oslog::CHUNK / 100;
    let mut all = Vec::with_capacity(n * 100);
    for _ in 0..n {
        all.extend_from_slice(&line);
        all.push(b'\n');
    }
    append(&f, &all);
    let mut got = 0;
    let mut passes = 0;
    loop {
        let p = t.pass().unwrap();
        passes += 1;
        assert!(
            p.lines.len() * 100 <= oslog::CHUNK + 100,
            "a pass holds at most a chunk"
        );
        got += p.lines.len();
        if !p.more {
            break;
        }
    }
    assert_eq!(got, n);
    assert!(passes >= 3);
    let _ = std::fs::remove_dir_all(&d);
}

/// A writer appends with O_APPEND while the tailer reads; each writer
/// "life" ends as newsyslog rotates: the file is renamed to `.0`, a new
/// empty one is made, the old writer still appends a few lines before it
/// is stopped, and the next writer appends to the new file. Every line
/// arrives exactly once, in order.
#[test]
fn the_unified_log_tailer_loses_nothing_from_a_concurrent_writer() {
    use std::io::Write;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;

    let d = tail_dir("concurrent");
    let f = d.join("oslog.ndjson");
    let f0 = d.join("oslog.ndjson.0");
    let lives = 6u64;
    let per_life = 3000u64;
    let late = 20u64;
    let done = Arc::new(AtomicBool::new(false));
    // How many lines the reader has returned so far. The writer rotates
    // only once the reader has caught up (a condition, not a sleep): a
    // reader starved on a slow runner for longer than a whole rotation
    // would otherwise find the file it was reading replaced twice over,
    // which newsyslog (minutes apart, 16 MiB) never does.
    let read_n = Arc::new(std::sync::atomic::AtomicU64::new(0));
    // Set even if the writer panics, so the reader loop always ends.
    struct Done(Arc<AtomicBool>);
    impl Drop for Done {
        fn drop(&mut self) {
            self.0.store(true, Ordering::SeqCst);
        }
    }
    let writer = {
        let (f, f0) = (f.clone(), f0.clone());
        let done = Done(Arc::clone(&done));
        let read_n = Arc::clone(&read_n);
        std::thread::spawn(move || {
            let _done = done;
            let mut n = 0u64;
            let caught_up = |n: u64| {
                let end = std::time::Instant::now() + Duration::from_secs(60);
                while read_n.load(Ordering::SeqCst) < n {
                    assert!(
                        std::time::Instant::now() < end,
                        "the reader did not catch up in 60 s"
                    );
                    std::thread::sleep(Duration::from_millis(1));
                }
            };
            let line = |w: &mut std::fs::File, n: &mut u64| {
                // Lines written in two parts, so the tailer sees cut lines.
                let s = format!("{{\"n\":{:08}}}\n", *n);
                let (a, b) = s.as_bytes().split_at(5);
                w.write_all(a).unwrap();
                w.write_all(b).unwrap();
                *n += 1;
            };
            for life in 0..lives {
                let mut w = std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(&f)
                    .unwrap();
                for _ in 0..per_life {
                    line(&mut w, &mut n);
                }
                if life + 1 < lives {
                    // This file's lines are all read, so the reader is on
                    // it (and, from life 1 on, left the one before).
                    caught_up(n);
                    // newsyslog: rename, a new empty file, then the old
                    // writer is stopped (a few lines still land in .0).
                    std::fs::rename(&f, &f0).unwrap();
                    std::fs::File::create(&f).unwrap();
                    for _ in 0..late {
                        line(&mut w, &mut n);
                    }
                    // newsyslog rotates at most every few minutes: the
                    // next life's first lines are read from the new file
                    // before the next rotation (the wait above).
                }
            }
        })
    };
    let mut t = oslog::Tailer::new(f.clone(), None).with_settle(Duration::from_millis(200));
    let mut got: Vec<u64> = Vec::new();
    let mut idle_since: Option<std::time::Instant> = None;
    let deadline = std::time::Instant::now() + Duration::from_secs(60);
    loop {
        assert!(
            std::time::Instant::now() < deadline,
            "the reader took over 60 s"
        );
        let finished = done.load(Ordering::SeqCst);
        let p = t.pass().unwrap();
        assert_eq!(p.skipped, 0, "nothing skipped");
        let empty = p.lines.is_empty() && !p.more;
        for l in p.lines {
            let s = std::str::from_utf8(&l).unwrap();
            got.push(s[5..13].parse().unwrap());
        }
        read_n.store(got.len() as u64, Ordering::SeqCst);
        if finished && empty {
            // idle for longer than the settle time: all read
            let since = *idle_since.get_or_insert_with(std::time::Instant::now);
            if since.elapsed() > Duration::from_millis(600) {
                break;
            }
        } else {
            idle_since = None;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    writer.join().expect("the writer finished");
    let want: Vec<u64> = (0..lives * per_life + (lives - 1) * late).collect();
    assert_eq!(got.len(), want.len(), "every line exactly once");
    assert_eq!(got, want, "in order");
    let _ = std::fs::remove_dir_all(&d);
}

/// The Tentacle stopped half way through a file that newsyslog then
/// rotated: after the restart it finishes `.0` from the saved offset,
/// then reads the new file; the tailer itself never renames or deletes.
#[test]
fn the_unified_log_tailer_resumes_in_the_rotated_file_after_a_restart() {
    use std::time::Duration;
    let d = tail_dir("resume0");
    let f = d.join("oslog.ndjson");
    let cur = d.join("oslog.cursor");
    let mut t = oslog::Tailer::new(f.clone(), Some(cur.clone())).with_settle(Duration::ZERO);
    append(&f, b"one\n");
    assert_eq!(t.pass().unwrap().lines, [b"one".to_vec()]);
    t.commit();
    drop(t);
    // While it is down: more lines, a rotation, lines in the new file.
    append(&f, b"two\n");
    std::fs::rename(&f, d.join("oslog.ndjson.0")).unwrap();
    append(&f, b"three\n");
    let mut t = oslog::Tailer::new(f.clone(), Some(cur.clone())).with_settle(Duration::ZERO);
    let mut got = Vec::new();
    for _ in 0..5 {
        let p = t.pass().unwrap();
        got.extend(p.lines);
        t.commit();
    }
    assert_eq!(got, [b"two".to_vec(), b"three".to_vec()]);
    assert!(
        d.join("oslog.ndjson.0").exists(),
        "never deleted by the reader"
    );
    // A second restart reads nothing again.
    drop(t);
    let mut t = oslog::Tailer::new(f.clone(), Some(cur)).with_settle(Duration::ZERO);
    assert!(t.pass().unwrap().lines.is_empty());
    let _ = std::fs::remove_dir_all(&d);
}

/// Two rotations before the end of a file was reached (a flood, FT-1852):
/// the file in between is in `.0` and is read before the current one.
#[test]
fn the_unified_log_tailer_reads_a_file_rotated_twice_past() {
    use std::time::Duration;
    for restart in [false, true] {
        let d = tail_dir(if restart { "twice-down" } else { "twice" });
        let f = d.join("oslog.ndjson");
        let f0 = d.join("oslog.ndjson.0");
        let cur = d.join("oslog.cursor");
        let open = || oslog::Tailer::new(f.clone(), Some(cur.clone())).with_settle(Duration::ZERO);
        let mut t = open();
        append(&f, b"one\n");
        assert_eq!(t.pass().unwrap().lines, [b"one".to_vec()]);
        t.commit();
        for line in [b"two\n".as_slice(), b"three\n"] {
            std::fs::rename(&f, &f0).unwrap();
            append(&f, line);
        }
        if restart {
            t = open();
        }
        let mut got = Vec::new();
        for _ in 0..8 {
            got.extend(t.pass().unwrap().lines);
            t.commit();
        }
        assert_eq!(got, [b"two".to_vec(), b"three".to_vec()], "{restart}");
        let _ = std::fs::remove_dir_all(&d);
    }
}

/// The job's own newsyslog and the hourly one rotate together while the
/// Tentacle is down (FT-1863): the file it was reading is in `.1`, its
/// unread end is read, then `.0`, then the current one.
#[test]
fn the_unified_log_tailer_reads_on_in_the_file_two_rotations_back() {
    use std::time::Duration;
    for restart in [false, true] {
        let d = tail_dir(if restart { "back-down" } else { "back" });
        let f = d.join("oslog.ndjson");
        let (f0, f1) = (d.join("oslog.ndjson.0"), d.join("oslog.ndjson.1"));
        let cur = d.join("oslog.cursor");
        let open = || oslog::Tailer::new(f.clone(), Some(cur.clone())).with_settle(Duration::ZERO);
        let mut t = open();
        append(&f, b"one\n");
        assert_eq!(t.pass().unwrap().lines, [b"one".to_vec()]);
        t.commit();
        append(&f, b"two\n");
        std::fs::rename(&f, &f0).unwrap();
        append(&f, b"three\n");
        std::fs::rename(&f0, &f1).unwrap();
        std::fs::rename(&f, &f0).unwrap();
        append(&f, b"four\n");
        if restart {
            t = open();
        }
        let mut got = Vec::new();
        for _ in 0..8 {
            got.extend(t.pass().unwrap().lines);
            t.commit();
        }
        let want = [b"two".to_vec(), b"three".to_vec(), b"four".to_vec()];
        assert_eq!(got, want, "{restart}");
        let _ = std::fs::remove_dir_all(&d);
    }
}

/// A file that was removed, not rotated: an older `.0` is not read again.
#[test]
fn the_unified_log_tailer_never_reads_an_older_rotated_file() {
    use std::time::Duration;
    let d = tail_dir("older0");
    let f = d.join("oslog.ndjson");
    append(&d.join("oslog.ndjson.0"), b"old\n");
    std::thread::sleep(Duration::from_millis(100));
    let mut t =
        oslog::Tailer::new(f.clone(), Some(d.join("oslog.cursor"))).with_settle(Duration::ZERO);
    append(&f, b"one\n");
    assert_eq!(t.pass().unwrap().lines, [b"one".to_vec()]);
    t.commit();
    std::fs::remove_file(&f).unwrap();
    append(&f, b"new\n");
    let mut got = Vec::new();
    for _ in 0..5 {
        got.extend(t.pass().unwrap().lines);
        t.commit();
    }
    assert_eq!(got, [b"new".to_vec()]);
    let _ = std::fs::remove_dir_all(&d);
}

// ---------- the predicate (FT-1852) ----------

/// A log line as the predicate sees it: process, type, subsystem, message.
type Line<'a> = (&'a str, &'a str, &'a str, &'a str);

/// The three kernel lines that filled the file (synthetic numbers), in both
/// forms `log` gives the first one, then lines that must stay.
fn predicate_lines() -> (Vec<Line<'static>>, Vec<Line<'static>>) {
    const SID: &str = "SID: 0x0 task: <decode: mismatch for [%p] got [SCALAR private sz:0]> buffer: 0x0  buffer->fClientTask = 0x0 not found";
    const SID_PRIVATE: &str =
        "SID: 0x1f task: <private> buffer: 0x2a  buffer->fClientTask = 0x0 not found";
    const QUIC: &str = "necp_request_quic_netstats: req quic stats, necp_client flow_registration flow_stats missing for pid 12 example curproc 13 other";
    const SKYWALK: &str = "progress_indicators_for_interface - nstat get ifflags and progressdigest resulted in Skywalk error, ifflags=4";
    let k = |m| ("kernel", "Error", "", m);
    let dropped = vec![k(SID), k(SID_PRIVATE), k(QUIC), k(SKYWALK)];
    let kept = vec![
        // the same text at another level
        ("kernel", "Fault", "", SID),
        ("kernel", "Fault", "", QUIC),
        // close to the shapes, but not them
        k("SID: 0x0 task: <private> buffer: 0x0 is corrupt"),
        k("SID: 0x0 I/O error on buffer->fClientTask = 0x0 not found"),
        k("necp_request_quic_netstats: req quic stats failed"),
        k("progress_indicators_for_interface - nstat get ifflags failed"),
        k("disk0s2: I/O error."),
        k("apfs_vfsop_sync: transaction failed, error 5"),
        ("kernel", "Fault", "", "example driver fault"),
        ("kernel", "Default", "", "panic(cpu 0 caller 0x0): example"),
        ("fsck", "Default", "", "read: I/O error"),
        ("kernel", "Error", "com.apple.apfs", "object map is damaged"),
    ];
    (dropped, kept)
}

/// `*` matches any run of characters; the whole text must match.
fn like(text: &str, pattern: &str) -> bool {
    match pattern.split_once('*') {
        None => text == pattern,
        Some((head, rest)) => text.strip_prefix(head).is_some_and(|t| {
            (0..=t.len())
                .filter(|&i| t.is_char_boundary(i))
                .any(|i| like(&t[i..], rest))
        }),
    }
}

/// The part of NSPredicate the fixed predicate uses, so that what it takes
/// is checked on any system (the Mac test below asks NSPredicate itself).
struct Eval<'a> {
    words: &'a [String],
    at: usize,
    line: Line<'a>,
}

impl Eval<'_> {
    fn next(&mut self) -> String {
        let w = self.words.get(self.at).cloned().unwrap_or_default();
        self.at += 1;
        w
    }

    fn peek(&self) -> &str {
        self.words.get(self.at).map_or("", String::as_str)
    }

    fn or(&mut self) -> bool {
        let mut v = self.and();
        while self.peek() == "OR" {
            self.next();
            v |= self.and();
        }
        v
    }

    fn and(&mut self) -> bool {
        let mut v = self.not();
        while self.peek() == "AND" {
            self.next();
            v &= self.not();
        }
        v
    }

    fn not(&mut self) -> bool {
        match self.next().as_str() {
            "NOT" => !self.not(),
            "(" => {
                let v = self.or();
                assert_eq!(self.next(), ")");
                v
            }
            key => {
                let (process, kind, subsystem, message) = self.line;
                let have = match key {
                    "process" => process,
                    "messageType" => kind,
                    "subsystem" => subsystem,
                    "eventMessage" => message,
                    other => panic!("unknown key {other}"),
                };
                let op = self.next();
                let want = self.next();
                let want = want.trim_matches('"');
                match op.as_str() {
                    "==" if key == "messageType" => have.eq_ignore_ascii_case(want),
                    "==" => have == want,
                    "CONTAINS[c]" => have.to_lowercase().contains(&want.to_lowercase()),
                    "LIKE" => like(have, want),
                    other => panic!("unknown operator {other}"),
                }
            }
        }
    }
}

fn takes(line: Line<'_>) -> bool {
    let mut words = Vec::new();
    let mut rest = oslog::PREDICATE.trim_start();
    while !rest.is_empty() {
        let end = match rest.as_bytes()[0] {
            b'(' | b')' => 1,
            b'"' => 2 + rest[1..].find('"').expect("a closed string"),
            _ => rest.find([' ', ')']).unwrap_or(rest.len()),
        };
        words.push(rest[..end].to_string());
        rest = rest[end..].trim_start();
    }
    let mut e = Eval {
        words: &words,
        at: 0,
        line,
    };
    let v = e.or();
    assert_eq!(e.at, words.len(), "the whole predicate was read");
    v
}

#[test]
fn the_predicate_leaves_out_the_three_flood_lines_and_keeps_real_errors() {
    let (dropped, kept) = predicate_lines();
    for l in dropped {
        assert!(!takes(l), "{l:?}");
    }
    for l in kept {
        assert!(takes(l), "{l:?}");
    }
}

/// On a Mac: the same lines through Apple's own NSPredicate (by `osascript`,
/// which every Mac has).
#[cfg(target_os = "macos")]
#[test]
fn nspredicate_leaves_out_the_three_flood_lines_and_keeps_real_errors() {
    const JS: &str = "ObjC.import('Foundation'); function run(a) { \
        var p = $.NSPredicate.predicateWithFormatArgumentArray(a[0], $([])); \
        return JSON.parse(a[1]).map(r => p.evaluateWithObject($(r)) ? '1' : '0').join(''); }";
    let (dropped, kept) = predicate_lines();
    let want = "0".repeat(dropped.len()) + &"1".repeat(kept.len());
    // `log` reads a bare `error` as the level; NSPredicate alone reads a
    // key, so each row holds those keys too.
    let rows: Vec<_> = dropped
        .iter()
        .chain(&kept)
        .map(|(process, kind, subsystem, message)| {
            serde_json::json!({
                "process": process, "messageType": kind, "subsystem": subsystem,
                "eventMessage": message, "error": "Error", "fault": "Fault",
            })
        })
        .collect();
    let out = std::process::Command::new("/usr/bin/osascript")
        .args(["-l", "JavaScript", "-e", JS, oslog::PREDICATE])
        .arg(serde_json::Value::from(rows).to_string())
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), want);
}

#[cfg(unix)]
#[test]
fn the_unified_log_tailer_refuses_unsafe_paths() {
    use std::os::unix::fs::PermissionsExt;

    let d = tail_dir("unsafe");
    // A symlink is never followed.
    let target = d.join("target.ndjson");
    append(&target, b"x\n");
    let link = d.join("link.ndjson");
    std::os::unix::fs::symlink(&target, &link).unwrap();
    assert!(oslog::open_checked(&link).is_err());
    assert!(oslog::Tailer::new(link, None).pass().is_err());
    // A directory is not a regular file.
    let dir = d.join("dir.ndjson");
    std::fs::create_dir(&dir).unwrap();
    assert!(oslog::open_checked(&dir).is_err());
    // Writable by others or by the group: refused.
    for mode in [0o666, 0o620] {
        let w = d.join(format!("w{mode:o}.ndjson"));
        append(&w, b"x\n");
        std::fs::set_permissions(&w, std::fs::Permissions::from_mode(mode)).unwrap();
        assert!(oslog::open_checked(&w).is_err(), "{mode:o}");
    }
    // Our own 0600 file is fine; a missing one is None.
    std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o600)).unwrap();
    assert!(oslog::open_checked(&target).unwrap().is_some());
    assert!(oslog::open_checked(&d.join("absent")).unwrap().is_none());
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_mac_with_no_config_keeps_the_unified_log_on() {
    use tentacle::config::{Config, Platform};

    let mac = Config::defaults_for("DV-0", Platform::Macos);
    assert_eq!(mac.platform, Platform::Macos);
    assert!(mac.collectors.oslog.enabled, "the Mac's own collector");
    assert!(!mac.collectors.journal.enabled && !mac.collectors.kmsg.enabled);
    mac.check().unwrap();
    let linux = Config::defaults_for("DV-0", Platform::Linux);
    assert!(!linux.collectors.oslog.enabled);
    assert!(linux.collectors.journal.enabled);
    // The no-config default is this system's platform.
    let native = Config::defaults("DV-0");
    assert_eq!(native.platform, Platform::native());
    assert_eq!(native.collectors.oslog.enabled, cfg!(target_os = "macos"));
}

/// On a Mac: Apple's `log` accepts the fixed predicate (a syntax error
/// makes it exit at once). Skipped where `log stream` is refused (not an
/// admin user).
#[cfg(target_os = "macos")]
#[test]
fn apples_log_accepts_the_predicate() {
    use std::process::{Command, Stdio};
    let a = oslog::argv(oslog::PREDICATE);
    let mut child = Command::new(&a[0])
        .args(&a[1..])
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    std::thread::sleep(std::time::Duration::from_secs(3));
    match child.try_wait().unwrap() {
        None => {
            let _ = child.kill();
            let _ = child.wait();
        }
        Some(status) => {
            let mut err = String::new();
            use std::io::Read;
            let _ = child.stderr.take().unwrap().read_to_string(&mut err);
            if err.to_lowercase().contains("admin") || err.contains("must be run as") {
                eprintln!("skipped: log stream refused here");
                return;
            }
            panic!("log exited ({status}): {err}");
        }
    }
}

// ---------- Mac metrics and power (FT-821 M4) ----------

fn text(name: &str) -> String {
    String::from_utf8(read(name)).unwrap()
}

#[test]
fn mac_sysctl_vm_stat_and_therm_parse() {
    let s = mac_metrics::parse_sysctl(&text("mac_sysctl.txt"));
    assert_eq!(s.load, Some((2.25, 1.5, 0.75)));
    assert_eq!(s.mem_bytes, Some(16 << 30));
    assert_eq!(s.swap, Some((2048 << 20, 512 << 20)));
    assert_eq!(s.boot_s, Some(1_797_000_000));
    assert_eq!(s.pressure, Some(2));
    // Junk and missing lines give nothing, never a panic.
    let j = mac_metrics::parse_sysctl(
        "vm.loadavg: { x y }\nhw.memsize: -1\nvm.swapusage: total = NaNM used = 1M\nnot a line",
    );
    assert_eq!(j, mac_metrics::Sysctl::default());

    let (page, counts) = mac_metrics::parse_vm_stat(&text("mac_vm_stat.txt"));
    assert_eq!(page, Some(16384));
    assert_eq!(counts.get("free"), Some(&65536));
    assert_eq!(counts.get("wired down"), Some(&200_000));
    assert!(!counts.contains_key("\"Translation faults\""));
    // free + inactive + speculative = 262144 pages of 16 KiB = 4 GiB.
    assert_eq!(mac_metrics::available_bytes(16384, &counts), 4 << 30);

    assert_eq!(
        mac_metrics::parse_therm(&text("mac_therm_ok.txt")),
        mac_metrics::Therm::default()
    );
    let t = mac_metrics::parse_therm(&text("mac_therm_limited.txt"));
    assert_eq!(t.thermal_warning, Some(2));
    assert_eq!(t.performance_warning, None);
    assert_eq!(t.cpu_speed_limit, Some(70));
}

#[test]
fn mac_metrics_events_sample_and_report_edges() {
    use tentacle::sys::FsStat;
    let s = mac_metrics::parse_sysctl(&text("mac_sysctl.txt"));
    let (page, counts) = mac_metrics::parse_vm_stat(&text("mac_vm_stat.txt"));
    let full = FsStat {
        total: 1000,
        avail: 30,
        free: 40,
        inodes_free: 5,
    };
    let r = mac_metrics::Readings {
        sysctl: s,
        vm: Some((page.unwrap(), counts)),
        therm: mac_metrics::parse_therm(&text("mac_therm_limited.txt")),
        disks: vec![("/System/Volumes/Data".into(), full)],
    };
    let mut m = mac_metrics::MacMetrics::new(std::time::Duration::from_secs(60), vec![]);
    let t0 = 1_797_000_600_000;
    let mut out = Vec::new();
    m.events("DV-0", t0, &r, &mut out);
    for e in &out {
        assert_eq!(e.source, Source::Metrics);
        assert_eq!(
            e.fields.get("os").map(String::as_str),
            Some("macos"),
            "{}",
            e.message
        );
        assert!(e.check().is_ok());
    }
    let sample = &out[0];
    assert_eq!(sample.message, "metrics sample");
    let f = |k: &str| sample.fields.get(k).map(String::as_str);
    assert_eq!(f("sample"), Some("metrics"));
    assert_eq!(f("load1"), Some("2.25"));
    assert_eq!(f("mem_total_kb"), Some("16777216"));
    assert_eq!(f("mem_available_kb"), Some("4194304"));
    assert_eq!(f("mem_used_pct"), Some("75"));
    assert_eq!(f("swap_used_pct"), Some("25"));
    assert_eq!(f("uptime_s"), Some("600"));
    assert_eq!(f("memory_pressure"), Some("warn"));
    let msgs: Vec<&str> = out.iter().map(|e| e.message.as_str()).collect();
    assert!(msgs.contains(&"memory pressure is warn"), "{msgs:?}");
    assert!(
        msgs.contains(&"thermal limit: CPU speed limited to 70%"),
        "{msgs:?}"
    );
    assert!(
        msgs.contains(&"disk sample /System/Volumes/Data"),
        "{msgs:?}"
    );
    assert!(
        !msgs.iter().any(|m| m.contains("% full")),
        "the pipeline judges a full disk, not the collector: {msgs:?}"
    );
    // The same readings a minute later: samples only, no repeats.
    let mut again = Vec::new();
    m.events("DV-0", t0 + 60_000, &r, &mut again);
    assert!(
        again.iter().all(|e| e.severity == Severity::Info),
        "{again:?}"
    );
    // Back to normal: one notice each.
    let ok = mac_metrics::Readings {
        sysctl: mac_metrics::Sysctl {
            pressure: Some(1),
            ..mac_metrics::Sysctl::default()
        },
        disks: vec![(
            "/System/Volumes/Data".into(),
            FsStat {
                total: 1000,
                avail: 900,
                free: 900,
                inodes_free: 5,
            },
        )],
        ..mac_metrics::Readings::default()
    };
    let mut back = Vec::new();
    m.events("DV-0", t0 + 120_000, &ok, &mut back);
    let notices = back
        .iter()
        .filter(|e| e.severity == Severity::Notice)
        .count();
    assert_eq!(notices, 2, "{back:?}");
}

#[test]
fn mac_battery_parses_and_needs_service_under_the_threshold() {
    let b = mac_power::parse_batt(&text("mac_pmset_batt.txt"));
    assert_eq!(b.source.as_deref(), Some("Battery Power"));
    assert_eq!(b.percent, Some(64));
    assert_eq!(b.state.as_deref(), Some("discharging"));
    let io = mac_power::parse_ioreg(&text("mac_ioreg_battery.txt"));
    assert_eq!(
        io.get("CycleCount"),
        Some(&1043),
        "the top-level key, not BatteryData's"
    );
    assert_eq!(io.get("BatteryInstalled"), Some(&1));
    assert_eq!(mac_power::capacity_pct(&io), Some(71.0));

    let mut p = mac_power::MacPower::new(std::time::Duration::from_secs(900), 80.0);
    let t0 = 1_797_000_000_000;
    let mut out = Vec::new();
    p.events("DV-0", t0, &b, Some(&io), &mut out);
    assert_eq!(out.len(), 2, "{out:?}");
    let sample = &out[0];
    assert_eq!(sample.severity, Severity::Info);
    let f = |k: &str| sample.fields.get(k).map(String::as_str);
    assert_eq!(f("check"), Some("battery"));
    assert_eq!(f("percent"), Some("64"));
    assert_eq!(f("cycle_count"), Some("1043"));
    assert_eq!(f("service"), None, "the sample never says service");
    let w = &out[1];
    assert_eq!(w.severity, Severity::Warning);
    assert_eq!(
        w.message,
        "battery needs service: 71% of design capacity, 1043 cycles"
    );
    assert_eq!(w.fields.get("service").map(String::as_str), Some("yes"));
    assert_eq!(w.fields.get("os").map(String::as_str), Some("macos"));
    // No serial or battery id anywhere.
    for e in &out {
        let all = format!("{e:?}");
        assert!(
            !all.contains("TESTSERIAL") && !all.contains("1234567"),
            "{all}"
        );
    }
    // Reminded once a day, not every poll.
    let mut again = Vec::new();
    p.events("DV-0", t0 + 900_000, &b, Some(&io), &mut again);
    assert_eq!(again.len(), 1);

    // A healthy battery: the sample only.
    let healthy = mac_power::parse_ioreg(
        "\"BatteryInstalled\" = Yes\n\"DesignCapacity\" = 6000\n\"AppleRawMaxCapacity\" = 5900\n\"PermanentFailureStatus\" = 0\n",
    );
    let mut p = mac_power::MacPower::new(std::time::Duration::from_secs(900), 80.0);
    let mut out = Vec::new();
    p.events("DV-0", t0, &b, Some(&healthy), &mut out);
    assert_eq!(out.len(), 1);
    // A permanent failure needs service whatever the capacity.
    let failed = mac_power::parse_ioreg(
        "\"BatteryInstalled\" = Yes\n\"DesignCapacity\" = 6000\n\"AppleRawMaxCapacity\" = 5900\n\"PermanentFailureStatus\" = 1\n",
    );
    let mut out = Vec::new();
    p.events("DV-0", t0, &b, Some(&failed), &mut out);
    assert!(out[1].message.contains("permanent failure"));

    // A desktop Mac: the power source only, no battery events.
    let desk = mac_power::parse_batt(&text("mac_pmset_batt_desktop.txt"));
    assert_eq!(desk.source.as_deref(), Some("AC Power"));
    assert_eq!(desk.percent, None);
    let mut p = mac_power::MacPower::new(std::time::Duration::from_secs(900), 80.0);
    let mut out = Vec::new();
    p.events("DV-0", t0, &desk, None, &mut out);
    assert_eq!(out.len(), 1);
    assert_eq!(
        out[0].fields.get("power_source").map(String::as_str),
        Some("AC Power")
    );
}

#[test]
fn mac_battery_service_warning_matches_the_mac_playbook() {
    let b = mac_power::parse_batt(&text("mac_pmset_batt.txt"));
    let io = mac_power::parse_ioreg(&text("mac_ioreg_battery.txt"));
    let mut p = mac_power::MacPower::new(std::time::Duration::from_secs(900), 80.0);
    let mut out = Vec::new();
    p.events("DV-0", 1_797_000_000_000, &b, Some(&io), &mut out);
    let planner = kora_core::Planner::starter().unwrap();
    let ctx = kora_core::planner::PlanContext::default();
    assert!(
        planner
            .matching(&out[1], &ctx)
            .contains(&"mac_battery_service")
    );
    assert!(
        !planner
            .matching(&out[0], &ctx)
            .contains(&"mac_battery_service")
    );
}

// ---------- Mac updates, posture, launchd and disk (FT-821 M5) ----------

#[test]
fn mac_launchctl_prefs_list_posture_and_diskutil_parse() {
    let j = mac_system::parse_launchctl(&text("mac_launchctl_print.txt"));
    assert_eq!(j.state.as_deref(), Some("running"));
    assert_eq!(j.runs, Some(7), "the job's own runs, not a nested block's");
    assert_eq!(j.last_exit, Some(78));
    assert_eq!(j.last_signal.as_deref(), Some("Abort trap: 6"));
    assert!(j.failing());
    let never = mac_system::parse_launchctl(
        "x = {\n\tstate = running\n\truns = 1\n\tlast exit code = (never exited)\n}\n",
    );
    assert_eq!(never.last_exit, None);
    assert!(!never.failing());
    assert_eq!(
        mac_system::parse_launchctl("junk\n\t= =\n"),
        mac_system::LaunchJob::default()
    );

    let p = mac_system::parse_su_prefs(&text("mac_su_prefs.txt"));
    assert_eq!(p.available, Some(2), "the top-level key, not a nested one");
    assert_eq!(p.recommended, Some(1));
    assert_eq!(p.last_success.as_deref(), Some("2026-01-02 03:04:05 +0000"));

    let l = mac_system::parse_su_list(&text("mac_su_list.txt"));
    assert_eq!(l.len(), 2);
    assert_eq!(l[0].label, "macOS Synthetic 99.1-99A1");
    assert!(l[0].restart && l[0].recommended);
    assert!(!l[1].restart);
    assert!(
        mac_system::parse_su_list("Software Update Tool\n\nNo new software available.\n")
            .is_empty()
    );

    let on = mac_system::parse_posture(
        "System Integrity Protection status: enabled.\n",
        "true\n",
        "Firewall is enabled. (State = 1)\n",
        "assessments enabled\n",
    );
    assert_eq!(on.settings().map(|(_, v)| v), [Some(true); 4]);
    let off = mac_system::parse_posture(
        "System Integrity Protection status: disabled.\n",
        "false\n",
        "Firewall is disabled. (State = 0)\n",
        "assessments disabled\n",
    );
    assert_eq!(off.settings().map(|(_, v)| v), [Some(false); 4]);
    let odd = mac_system::parse_posture("", "maybe", "?", "");
    assert_eq!(odd.settings().map(|(_, v)| v), [None; 4]);

    assert_eq!(
        mac_system::parse_diskutil_smart(&text("mac_diskutil_info.txt")).as_deref(),
        Some("Verified")
    );
    assert_eq!(mac_system::parse_diskutil_smart("no such line"), None);
    assert!(mac_system::on_ac(&text("mac_pmset_batt_desktop.txt")));
}

#[test]
fn mac_system_events_match_the_mac_playbooks() {
    use kora_core::Event;
    use kora_core::planner::{PlanContext, Planner};
    let mut planner = Planner::starter().unwrap();
    let ctx = PlanContext {
        now_ms: 1,
        ..PlanContext::default()
    };
    let playbooks_for = |planner: &mut Planner, e: &Event| -> Vec<String> {
        planner
            .plan(e, &ctx)
            .plans
            .into_iter()
            .map(|w| w.playbook)
            .collect()
    };
    let mut m = mac_system::MacSystem::new(
        std::time::Duration::from_secs(300),
        vec!["org.example.synthetic".into()],
        3,
        std::time::Duration::from_secs(1800),
    );
    let failing = |runs| mac_system::LaunchJob {
        state: Some("waiting".into()),
        runs: Some(runs),
        last_exit: Some(78),
        last_signal: None,
    };
    // A crash loop: runs climb by 3 within the window, failing.
    let mut out = Vec::new();
    for (i, runs) in [10u64, 11, 12, 13].iter().enumerate() {
        m.launchd_events(
            "DV-0",
            60_000 * i as i64,
            "org.example.synthetic",
            Some(&failing(*runs)),
            &mut out,
        );
    }
    assert_eq!(out.len(), 1, "one report");
    let e = &out[0];
    assert_eq!(e.field("state"), Some("crash_loop"));
    assert_eq!(e.unit.as_deref(), Some("org.example.synthetic"));
    assert!(playbooks_for(&mut planner, e).contains(&"mac_launchd_crash_loop".to_string()));
    // Still looping within the window: quiet.
    out.clear();
    m.launchd_events(
        "DV-0",
        300_000,
        "org.example.synthetic",
        Some(&failing(20)),
        &mut out,
    );
    assert!(out.is_empty());
    // Climbing runs with a clean exit is not a crash loop.
    let mut m2 = mac_system::MacSystem::new(
        std::time::Duration::from_secs(300),
        vec![],
        3,
        std::time::Duration::from_secs(1800),
    );
    let clean = |runs| mac_system::LaunchJob {
        runs: Some(runs),
        last_exit: Some(0),
        ..Default::default()
    };
    for (i, r) in [1u64, 5, 9].iter().enumerate() {
        m2.launchd_events(
            "DV-0",
            i as i64 * 1000,
            "org.example.clean",
            Some(&clean(*r)),
            &mut out,
        );
    }
    assert!(out.is_empty());
    m2.launchd_events("DV-0", 1, "org.example.gone", None, &mut out);
    assert_eq!(out[0].field("state"), Some("missing"));
    out.clear();

    // Updates waiting: once a day, from the prefs or the list.
    let prefs = mac_system::parse_su_prefs(&text("mac_su_prefs.txt"));
    m.prefs_events("DV-0", 0, &prefs, &mut out);
    let waiting: Vec<&Event> = out
        .iter()
        .filter(|e| e.field("state") == Some("waiting"))
        .collect();
    assert_eq!(waiting.len(), 1);
    assert!(playbooks_for(&mut planner, waiting[0]).contains(&"mac_updates_waiting".to_string()));
    out.clear();
    m.prefs_events("DV-0", 3_600_000, &prefs, &mut out);
    assert!(
        out.iter().all(|e| e.field("state") != Some("waiting")),
        "not again within the day"
    );
    out.clear();
    m.list_events(
        "DV-0",
        3_700_000,
        &mac_system::parse_su_list(&text("mac_su_list.txt")),
        &mut out,
    );
    assert_eq!(out.len(), 1);
    assert!(out[0].message.contains("restart needed"));
    out.clear();

    // Posture: one sample and one warning per setting that is off.
    let off = mac_system::parse_posture(
        "status: enabled.",
        "false",
        "Firewall is disabled. (State = 0)",
        "assessments enabled",
    );
    m.posture_events("DV-0", 0, &off, &mut out);
    let offs: Vec<&Event> = out
        .iter()
        .filter(|e| e.field("state") == Some("off"))
        .collect();
    assert_eq!(
        offs.iter()
            .map(|e| e.field("setting").unwrap())
            .collect::<Vec<_>>(),
        ["filevault", "firewall"]
    );
    assert!(playbooks_for(&mut planner, offs[0]).contains(&"mac_posture_off".to_string()));
    out.clear();

    // The disk: Verified is a sample; Failing is an urgent playbook.
    m.disk_events("DV-0", 0, Some("Verified"), &mut out);
    assert_eq!(out[0].severity, Severity::Info);
    m.disk_events("DV-0", 0, Some("Failing"), &mut out);
    assert!(playbooks_for(&mut planner, &out[1]).contains(&"mac_smart_failing".to_string()));
    assert!(out.iter().all(|e| e.field("os") == Some("macos")));
}

#[test]
fn the_ha_app_profile_drops_routine_supervisor_lines_and_keeps_the_rest() {
    use kora_core::Event;
    use tentacle::collectors::quiet::Quiet;
    use tentacle::config::Config;

    let c = Config::load(&dist("ha-app/tentacle.ha-app.toml")).unwrap();
    let j = &c.collectors.journal;
    // The shipped template names no address.
    assert!(j.quiet_ssh_sources.is_empty());
    let q = Quiet::new(
        j.quiet_units
            .iter()
            .chain(&j.extra_quiet_units)
            .cloned()
            .collect(),
        j.quiet_lines
            .iter()
            .chain(&j.extra_quiet_lines)
            .cloned()
            .collect(),
    );
    let sup = |sev: Severity, msg: &str| {
        Event::new("DV-0", Source::Journal, 1, sev, msg)
            .with_field("identifier", "hassio_supervisor")
    };
    for m in [
        "\u{1b}[32m2026-01-02 03:04:05.678 INFO (MainThread) [supervisor.api.middleware.security] /host/info access from aaaa1111_flynnos_tentacle\u{1b}[0m",
        "2026-01-02 03:04:05.678 INFO (MainThread) [supervisor.api.middleware.security] /os/info access from aaaa1111_flynnos_tentacle",
        "2026-01-02 03:04:05.678 INFO (MainThread) [supervisor.store.git] Update app /data/apps/git/abcd1234 repository from https://example.test/apps",
        "2026-01-02 03:04:05.678 INFO (MainThread) [supervisor.store] Loading apps from store: 9 all - 0 new - 0 remove",
    ] {
        assert!(q.drops(&sup(Severity::Info, m)), "{m}");
    }
    for (sev, m) in [
        (
            Severity::Warning,
            "2026-01-02 03:04:05.678 WARNING (MainThread) [supervisor.api.middleware.security] /host/info access from aaaa1111_flynnos_tentacle",
        ),
        (
            Severity::Info,
            "2026-01-02 03:04:05.678 INFO (MainThread) [supervisor.api.middleware.security] /host/info access from aaaa1111_other_app",
        ),
        (
            Severity::Info,
            "2026-01-02 03:04:05.678 INFO (MainThread) [supervisor.store.git] Update app /data/apps/git/abcd1234 repository failed from https://example.test/apps",
        ),
        (
            Severity::Error,
            "2026-01-02 03:04:05.678 ERROR (MainThread) [supervisor.store] Loading apps from store: broken",
        ),
    ] {
        assert!(!q.drops(&sup(sev, m)), "{m}");
    }
}

#[test]
fn the_ha_app_profile_rolls_up_chatty_lines_and_keeps_new_errors() {
    use kora_core::Event;
    use tentacle::collectors::rollup::Rollup;
    use tentacle::config::Config;

    let c = Config::load(&dist("ha-app/tentacle.ha-app.toml")).unwrap();
    let j = &c.collectors.journal;
    assert!(j.rollup_tracebacks);
    assert_eq!(j.rollup_window_s, 300);
    let mut r = Rollup::new(
        j.rollup_lines.clone(),
        j.rollup_tracebacks,
        j.rollup_window_s,
    );
    assert!(r.active());

    let line = |ident: &str, container: bool, sev: Severity, msg: &str| {
        let e = Event::new("DV-0", Source::Journal, 1, sev, msg).with_field("identifier", ident);
        if container {
            e.with_container(ident)
        } else {
            e
        }
    };
    let bt = || {
        line(
            "bluetoothd",
            false,
            Severity::Error,
            "No matching connection for device",
        )
    };
    let bms = "app_0000_batmon";
    let mq = "app_core_mosquitto";
    let rolled = [
        bt(),
        bt(),
        // The battery monitor's and Mosquitto's routine info lines are dropped
        // before the roll-up (see the quiet test below).
        // Traceback body lines, printed one journal line at a time.
        line(
            bms,
            true,
            Severity::Error,
            "Traceback (most recent call last):",
        ),
        line(
            bms,
            true,
            Severity::Error,
            "  File \"/app/lib/errors.py\", line 9, in _call",
        ),
        line(
            bms,
            true,
            Severity::Error,
            "    reply = await self._bus.call(",
        ),
        line(bms, true, Severity::Error, "            ^^^^^^^^^^"),
        line(bms, true, Severity::Error, ""),
        line(
            bms,
            true,
            Severity::Error,
            "The above exception was the direct cause of the following exception:",
        ),
    ];
    for e in &rolled {
        assert!(r.add(e, 1_000), "{:?}", e.message);
    }
    let kept = [
        // A different Bluetooth error, and the same line at critical.
        line(
            "bluetoothd",
            false,
            Severity::Error,
            "Failed to set mode: Busy (0x0a)",
        ),
        line(
            "bluetoothd",
            false,
            Severity::Critical,
            "No matching connection for device",
        ),
        // A real error from the battery monitor, and the traceback's head
        // and exception lines.
        line(
            bms,
            true,
            Severity::Error,
            "13:16:40 ERROR [main] 2 exceptions occurred fetching BMSs",
        ),
        line(
            bms,
            true,
            Severity::Error,
            "13:16:40 ERROR [sampling] Stack: Traceback (most recent call last):",
        ),
        line(bms, true, Severity::Error, "EOFError"),
        // A batmon warning that says "connected", and a new error kind.
        line(
            bms,
            true,
            Severity::Warning,
            "13:16:38 WARNING [sampling] connected bms twice",
        ),
        line(bms, true, Severity::Error, "Segmentation fault"),
        // The same sample lines at warning, or a failed read, are kept.
        // A WARNING in the text with the stream's info priority is kept too.
        line(
            bms,
            true,
            Severity::Info,
            "13:16:38 WARNING [sampling] pack_1 volt=[3300] temp=[20]",
        ),
        line(
            bms,
            true,
            Severity::Warning,
            "13:16:38 WARNING [sampling] pack_1 volt=[3300,3301] temp=[20]",
        ),
        line(
            bms,
            true,
            Severity::Error,
            "13:16:38 ERROR [sampling] JbdBt(<mac>,pack_1) times: connect=1.2s fetch=timeout",
        ),
        // An MQTT client dropped for a reason, or a failed connect.
        line(
            mq,
            true,
            Severity::Info,
            "2026-01-02 03:04:05: Client x disconnected, not authorised.",
        ),
        line(
            mq,
            true,
            Severity::Info,
            "2026-01-02 03:04:05: New connection from 192.0.2.1:40000 on port 1883 failed: timeout",
        ),
        // Indented body lines that mention a failure.
        line(bms, true, Severity::Error, "    error: disk full"),
        line(
            bms,
            true,
            Severity::Error,
            "  | ConnectionRefusedError: [Errno 111] Connect call failed",
        ),
        // An indented line from a process outside a container.
        line("someservice", false, Severity::Error, "    indented"),
    ];
    for e in &kept {
        assert!(!r.add(e, 1_000), "{:?}", e.message);
    }

    // Nothing before the window is over; then one summary per rule and source.
    assert!(r.flush("DV-0", 200_000, false).is_empty());
    let out = r.flush("DV-0", 301_000, false);
    assert_eq!(out.len(), 2, "{out:?}");
    let get = |name: &str| out.iter().find(|e| e.fields["rollup"] == name).unwrap();
    let b = get("bluetooth no matching connection");
    assert_eq!(b.severity, Severity::Warning);
    assert_eq!(b.fields["rolled"], "2");
    assert_eq!(b.fields["rolled_max"], "error");
    assert_eq!(b.fields["window_s"], "300");
    assert_eq!(
        b.message,
        "bluetooth no matching connection: 2 lines from bluetoothd in 300s (rolled up)"
    );
    let t = get("traceback lines");
    assert_eq!(t.severity, Severity::Notice);
    assert_eq!(t.fields["rolled"], "6");
    assert_eq!(t.container.as_deref(), Some(bms));
    // The window is empty again.
    assert!(r.flush("DV-0", 900_000, true).is_empty());

    // The default config rolls nothing up.
    let d = Config::parse("device = \"DV-0\"").unwrap();
    let mut none = Rollup::new(
        d.collectors.journal.rollup_lines.clone(),
        d.collectors.journal.rollup_tracebacks,
        d.collectors.journal.rollup_window_s,
    );
    assert!(!none.active());
    assert!(!none.add(&bt(), 1));
    assert!(!none.add(&line(bms, true, Severity::Error, "  File \"x\""), 1));
}

#[test]
fn the_example_config_documents_warn_only_apps_and_journal_lines_follow_it() {
    use tentacle::collectors::quiet::Quiet;
    use tentacle::config::Config;

    // The shipped files name no app; the example shows the key, commented.
    let text = std::fs::read_to_string(dist("tentacle.example.toml")).unwrap();
    assert!(text.contains("# warn_only_apps = [\"example-media-server\""));
    for f in ["tentacle.example.toml", "ha-app/tentacle.ha-app.toml"] {
        let c = Config::load(&dist(f)).unwrap();
        assert!(c.collectors.journal.warn_only_apps.is_empty(), "{f}");
    }
    // A device that sets it parses.
    let c = Config::parse(
        "device = \"x\"\n[collectors.journal]\nwarn_only_apps = [\"example-app-*\"]\n",
    )
    .unwrap();
    let q = Quiet::new(Vec::new(), Vec::new())
        .with_warn_only_apps(c.collectors.journal.warn_only_apps.clone());

    // Synthetic journal entries of a container using the journald driver:
    // the stream is error level whatever the line says; the line's own
    // level word decides.
    let entry = |msg: &str| {
        let j = serde_json::json!({
            "MESSAGE": msg,
            "PRIORITY": "3",
            "CONTAINER_NAME": "example-app-one",
            "_COMM": "dockerd",
            "_SYSTEMD_UNIT": "docker.service",
            "SYSLOG_IDENTIFIER": "example-app-one",
            "_TRANSPORT": "journal",
            "__REALTIME_TIMESTAMP": "1767323045000000",
        });
        journal::parse_line("DV-0", j.to_string().as_bytes())
            .unwrap()
            .event
    };
    let info = entry("2026-01-02 03:04:05 INFO request served");
    assert_eq!(info.severity, Severity::Info);
    assert!(q.drops(&info));
    let warn = entry("2026-01-02 03:04:05 WARNING queue is long");
    assert_eq!(warn.severity, Severity::Warning);
    assert!(!q.drops(&warn));
    let err = entry("2026-01-02 03:04:05 ERROR cannot reach database");
    assert_eq!(err.severity, Severity::Error);
    assert!(!q.drops(&err));
}

#[test]
fn the_ha_app_profile_drops_what_home_assistant_logs_at_error_priority() {
    use tentacle::collectors::quiet::Quiet;
    use tentacle::config::{Config, Platform};

    // The agent builds the filter like this (agent.rs): the shipped HA
    // profile plus the app's quiet_ssh_sources option.
    let c = Config::load(&dist("ha-app/tentacle.ha-app.toml")).unwrap();
    assert_eq!(c.platform, Platform::HaApp);
    let j = &c.collectors.journal;
    let q = Quiet::new(
        j.quiet_units
            .iter()
            .chain(&j.extra_quiet_units)
            .cloned()
            .collect(),
        j.quiet_lines
            .iter()
            .chain(&j.extra_quiet_lines)
            .cloned()
            .collect(),
    )
    .with_user_managers(j.quiet_user_managers)
    .with_ha_app(c.platform == Platform::HaApp)
    .with_ssh_sources(vec!["192.0.2.10".into()])
    .with_warn_only_apps(j.warn_only_apps.clone());

    // Journal entries in the shape Home Assistant's Docker journal driver
    // writes: priority 3 (error) for every container line, the container's
    // name as the identifier, docker.service as the unit.
    let entry = |ident: &str, pid: &str, msg: &str| {
        let j = serde_json::json!({
            "MESSAGE": msg,
            "PRIORITY": "3",
            "SYSLOG_IDENTIFIER": ident,
            "_SYSTEMD_UNIT": "docker.service",
            "_PID": pid,
            "_TRANSPORT": "journal",
            "__REALTIME_TIMESTAMP": "1767323045000000",
        });
        journal::parse_line("DV-0", j.to_string().as_bytes())
            .unwrap()
            .event
    };

    // The SSH app's closes from the health check: dropped.
    let ssh = entry(
        "app_core_ssh",
        "646",
        "Connection closed by 192.0.2.10 port 59434 [preauth]",
    );
    assert_eq!(ssh.severity, Severity::Error);
    assert!(q.drops(&ssh));
    // The same line from another peer, or naming a user: kept.
    for m in [
        "Connection closed by 192.0.2.99 port 59434 [preauth]",
        "Connection closed by authenticating user root 192.0.2.10 port 59434 [preauth]",
    ] {
        assert!(!q.drops(&entry("app_core_ssh", "646", m)), "{m}");
    }

    // The Tentacle app's own startup and status lines: dropped. A push
    // failure: kept.
    let own = "app_20a8162f_flynnos_tentacle";
    assert!(q.drops(&entry(
        own,
        "1",
        "tentacle: started: device DV-0, warn mode, collectors journal,metrics"
    )));
    assert!(!q.drops(&entry(
        own,
        "1",
        "tentacle: push to Kora failed: connection refused"
    )));

    // Supervisor routine lines (INFO in the text): dropped. Its errors and
    // warnings, and Core's: kept.
    let sup = "hassio_supervisor";
    assert!(q.drops(&entry(
        sup,
        "2",
        "2026-01-02 03:04:05.678 INFO (MainThread) [supervisor.resolution.checks.base] Run check for dns_server_failed/dns_server"
    )));
    for (ident, m) in [
        (
            sup,
            "2026-01-02 03:04:05.678 ERROR (MainThread) [supervisor.docker.manager] Can't start app",
        ),
        (
            "homeassistant",
            "2026-01-02 03:04:05.678 WARNING (MainThread) [homeassistant.components.x] Slow update",
        ),
        (
            "homeassistant",
            "2026-01-02 03:04:05.678 ERROR (MainThread) [homeassistant.components.x] Setup failed",
        ),
    ] {
        assert!(!q.drops(&entry(ident, "2", m)), "{m}");
    }
}

/// The HA profile's filter as the agent builds it, plus an entry maker in
/// the shape Home Assistant's Docker journal driver writes (priority 3 for
/// every container line, the container as identifier, `docker.service`).
fn ha_profile_quiet() -> tentacle::collectors::quiet::Quiet {
    use tentacle::collectors::quiet::Quiet;
    use tentacle::config::{Config, Platform};

    let c = Config::load(&dist("ha-app/tentacle.ha-app.toml")).unwrap();
    assert_eq!(c.platform, Platform::HaApp);
    let j = &c.collectors.journal;
    Quiet::new(
        j.quiet_units
            .iter()
            .chain(&j.extra_quiet_units)
            .cloned()
            .collect(),
        j.quiet_lines
            .iter()
            .chain(&j.extra_quiet_lines)
            .cloned()
            .collect(),
    )
    .with_user_managers(j.quiet_user_managers)
    .with_ha_app(true)
    .with_warn_only_apps(j.warn_only_apps.clone())
}

fn ha_entry(ident: &str, msg: &str) -> kora_core::Event {
    let j = serde_json::json!({
        "MESSAGE": msg,
        "PRIORITY": "3",
        "SYSLOG_IDENTIFIER": ident,
        "_SYSTEMD_UNIT": "docker.service",
        "_PID": "700",
        "_TRANSPORT": "journal",
        "__REALTIME_TIMESTAMP": "1767323045000000",
    });
    journal::parse_line("DV-0", j.to_string().as_bytes())
        .unwrap()
        .event
}

#[test]
fn ha_profile_drops_the_tentacle_apps_own_supervisor_polls_and_nothing_else_there() {
    let q = ha_profile_quiet();
    let sup = |m: &str| ha_entry("hassio_supervisor", m);
    // The seven endpoints the Tentacle polls, from the Tentacle app.
    for ep in [
        "/info",
        "/host/info",
        "/os/info",
        "/core/info",
        "/supervisor/info",
        "/resolution/info",
        "/backups/info",
    ] {
        let m = format!(
            "2026-01-02 03:04:05.678 INFO (MainThread) [supervisor.api.middleware.security] {ep} access from aaaa1111_flynnos_tentacle"
        );
        assert!(q.drops(&sup(&m)), "{m}");
    }
    // Not from the Tentacle app, an endpoint it does not poll, another
    // identifier, or a warning or error: kept.
    for (ident, m) in [
        (
            "hassio_supervisor",
            "2026-01-02 03:04:05.678 INFO (MainThread) [supervisor.api.middleware.security] /host/info access from core_example",
        ),
        (
            "hassio_supervisor",
            "2026-01-02 03:04:05.678 INFO (MainThread) [supervisor.api.middleware.security] /addons/aaaa1111_x/stop access from aaaa1111_flynnos_tentacle",
        ),
        (
            "hassio_supervisor",
            "2026-01-02 03:04:05.678 WARNING (MainThread) [supervisor.api.middleware.security] /host/info access from aaaa1111_flynnos_tentacle",
        ),
        (
            "hassio_supervisor",
            "2026-01-02 03:04:05.678 ERROR (MainThread) [supervisor.api.middleware.security] /host/info access from aaaa1111_flynnos_tentacle",
        ),
        (
            "app_example_one",
            "2026-01-02 03:04:05.678 INFO (MainThread) [supervisor.api.middleware.security] /host/info access from aaaa1111_flynnos_tentacle",
        ),
    ] {
        assert!(!q.drops(&ha_entry(ident, m)), "{ident} {m}");
    }
}

#[test]
fn ha_profile_drops_routine_battery_monitor_info_lines_and_keeps_its_errors() {
    let q = ha_profile_quiet();
    let bms = "app_0000_batmon";
    for m in [
        "13:16:38 INFO [sampling] connected bms JbdBt(<mac>,pack_1)!",
        "13:16:38 INFO [sampling] pack_1 volt=[3300,3301,3302] temp=[20, 21]",
        "13:16:38 INFO [sampling] pack_1: BmsSampl(50%,U=52.1V,I=-1.2A,P=-62W,Q=50/100Ah,mos=nan\u{b0}C)",
        "13:16:38 INFO [sampling] JbdBt(<mac>,pack_1) times: connect=1.2s fetch=0.8s",
        "13:16:38 INFO [sampling] JbdBt(<mac>,pack_1) device info: DeviceInfo(mf_name='Example', model_number='X1', hw_version='1')",
        "13:16:38 INFO [bt] bt_diagnostics scan: seen rssi=-70 devices=3",
        "13:16:38 INFO [sampling] JbdBt(<mac>,pack_1) stack: Bleak 0.22.3 BlueZ 5.72",
    ] {
        assert!(q.drops(&ha_entry(bms, m)), "{m}");
    }
    // Real problems stay: errors and warnings, by their own level word
    // (the stream says error for all of them), and failure words.
    for m in [
        "13:16:40 ERROR [main] 2 exceptions occurred fetching BMSs",
        "13:16:40 ERROR [sampling] JbdBt(<mac>,pack_1) times: connect=1.2s fetch=timeout",
        "13:16:40 ERROR [sampling] TimeoutError: timed out reading pack_1",
        "13:16:38 WARNING [sampling] pack_1 volt=[3300] temp=[20]",
        "13:16:40 ERROR [bt] bt_diagnostics scan: seen rssi=-70 failed",
        "EOFError",
        "Traceback (most recent call last):",
    ] {
        assert!(!q.drops(&ha_entry(bms, m)), "{m}");
    }
    // The same text from another container is not touched.
    assert!(!q.drops(&ha_entry(
        "app_example_one",
        "13:16:38 INFO [sampling] pack_1 volt=[3300,3301,3302] temp=[20, 21]"
    )));
}

#[test]
fn ha_profile_drops_routine_mosquitto_lines_and_keeps_the_rest() {
    let q = ha_profile_quiet();
    let mq = "app_core_mosquitto";
    for m in [
        "1767323045: Saving in-memory database to /data//mosquitto.db.",
        "2026-01-02 03:04:05: New connection from 192.0.2.1:40000 on port 1883.",
        "2026-01-02 03:04:05: Client 192.0.2.1 [192.0.2.1:40000] disconnected: connection closed by client.",
    ] {
        assert!(q.drops(&ha_entry(mq, m)), "{m}");
    }
    for m in [
        "2026-01-02 03:04:05: Client x disconnected, not authorised.",
        "2026-01-02 03:04:05: New connection from 192.0.2.1:40000 on port 1883 failed: timeout",
        "2026-01-02 03:04:05: Error: Address already in use",
        "2026-01-02 03:04:05: Socket error on client x, disconnecting.",
        "2026-01-02 03:04:05: Saving in-memory database to /data//other.db.",
    ] {
        assert!(!q.drops(&ha_entry(mq, m)), "{m}");
    }
    assert!(!q.drops(&ha_entry(
        "app_example_one",
        "1767323045: Saving in-memory database to /data//mosquitto.db."
    )));
}

#[test]
fn ha_profile_keeps_core_errors_warnings_and_bluetooth_warnings() {
    let q = ha_profile_quiet();
    for (ident, m) in [
        (
            "homeassistant",
            "2026-01-02 03:04:05.678 ERROR (MainThread) [androidtv.adb_manager] Failed to connect to 192.0.2.5:5555",
        ),
        (
            "homeassistant",
            "2026-01-02 03:04:05.678 WARNING (MainThread) [homeassistant.components.androidtv] Slow update",
        ),
        (
            "homeassistant",
            "\u{1b}[31m2026-01-02 03:04:05.678 ERROR (MainThread) [homeassistant.components.x] Setup failed\u{1b}[0m",
        ),
        (
            "bluetoothd",
            "src/device.c:device_bonding_failed() status 14",
        ),
    ] {
        assert!(!q.drops(&ha_entry(ident, m)), "{ident} {m}");
    }
}

/// FT-1134, end to end on synthetic data: the app's real `tentacle-config.sh`
/// writes the profile with a `quiet_ssh_sources` option, the agent's own
/// filter is built from that file, and the journal collector (a fake
/// `journalctl` standing in for the host journal) reads SSH app lines shaped
/// like the live ones: error priority, the container's name as identifier,
/// and a MESSAGE that ends in a carriage return, which journalctl sends as a
/// byte array. The health check's closes must not reach the sink.
#[test]
fn the_ha_app_config_script_and_journal_drop_the_health_checks_ssh_closes() {
    use std::os::unix::fs::PermissionsExt;
    use std::sync::atomic::{AtomicBool, AtomicU64};
    use std::sync::{Arc, Mutex, mpsc};
    use tentacle::collectors::quiet::Quiet;
    use tentacle::collectors::{Collector, Sink};
    use tentacle::config::{Config, Platform};

    let dir = std::env::temp_dir().join(format!("tentacle-ft1134-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    // 1. The real script, on the options an operator would set.
    let script =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../addons/tentacle/tentacle-config.sh");
    let out = std::process::Command::new("bash")
        .arg(&script)
        .arg(dist("ha-app/tentacle.ha-app.toml"))
        .arg(&dir)
        .args(["DV-0", "https://kora.example.test:8443"])
        .arg("0".repeat(64))
        .args(["", "192.0.2.10"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let toml = std::fs::read_to_string(dir.join("tentacle.toml")).unwrap();
    assert!(
        toml.lines()
            .any(|l| l == "quiet_ssh_sources = [\"192.0.2.10\"]"),
        "line not written"
    );

    // 2. The agent's filter, from that file.
    let c = Config::load(&dir.join("tentacle.toml")).unwrap();
    assert_eq!(c.platform, Platform::HaApp);
    assert_eq!(c.collectors.journal.quiet_ssh_sources, ["192.0.2.10"]);
    let q = Quiet::from_config(&c.collectors.journal, c.platform == Platform::HaApp);

    // 3. Journal entries as journalctl -o json writes them.
    let bytes = |m: &str| {
        m.bytes()
            .map(|b| b.to_string())
            .collect::<Vec<_>>()
            .join(",")
    };
    let entry = |ident: &str, message_json: &str, n: u32| {
        format!(
            "{{\"MESSAGE\":{message_json},\"PRIORITY\":\"3\",\"SYSLOG_IDENTIFIER\":\"{ident}\",\
             \"CONTAINER_NAME\":\"{ident}\",\"_COMM\":\"dockerd\",\"_SYSTEMD_UNIT\":\"docker.service\",\"_PID\":\"646\",\
             \"_TRANSPORT\":\"journal\",\"__CURSOR\":\"s=1;i={n}\",\"__REALTIME_TIMESTAMP\":\"1767323045000000\"}}"
        )
    };
    let closed = "Connection closed by 192.0.2.10 port 41548 [preauth]";
    let lines = [
        // The live shape: bytes, ending in CR.
        entry(
            "app_core_ssh",
            &format!("[{}]", bytes(&format!("{closed}\r"))),
            1,
        ),
        // Text, ending in a space.
        entry("app_core_ssh", &format!("\"{closed} \""), 2),
        // Text, no trailing character.
        entry("app_core_ssh", &format!("\"{closed}\""), 3),
        // Another peer: kept.
        entry(
            "app_core_ssh",
            "\"Connection closed by 192.0.2.99 port 41548 [preauth] \"",
            4,
        ),
    ];
    let fake = dir.join("journalctl");
    let mut body = String::from("#!/bin/sh\n");
    for l in &lines {
        body.push_str(&format!("echo '{l}'\n"));
    }
    std::fs::write(&fake, body).unwrap();
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();

    let (tx, rx) = mpsc::sync_channel(16);
    let mut sink = Sink::new(
        "journal",
        "DV-0",
        600,
        tx,
        Arc::new(AtomicBool::new(false)),
        Arc::new(Mutex::default()),
        Arc::new(AtomicU64::new(0)),
    );
    let mut j = journal::Journal::new(
        fake.display().to_string(),
        None,
        None,
        Arc::new(AtomicBool::new(false)),
    )
    .with_quiet(q);
    assert_eq!(j.run(&mut sink).unwrap_err(), "journalctl exited");
    let got: Vec<String> = rx.try_iter().map(|r| r.event.message).collect();
    assert_eq!(
        got,
        ["Connection closed by 192.0.2.99 port 41548 [preauth] "],
        "only the other peer's line is forwarded, text unchanged"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

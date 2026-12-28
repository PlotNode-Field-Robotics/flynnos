//! FT-1367 on the device: the confirm checks are answered from the device
//! (read only, with a time limit), stamped on the event, used by the
//! Tentacle's own plan, and a log line cannot forge them. Synthetic data
//! only; every path is a temporary directory.

use std::collections::BTreeSet;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use kora_core::planner::FIELD_CLEAN_REMOVAL;
use kora_core::reality::{FIELD_CHECKS, decode_checks, units_digest};
use kora_core::wire::CheckOutcome;
use kora_core::{Event, Severity, Source};
use tentacle::pipeline::{Out, Pipeline, Settings};
use tentacle::probe::{Facts, ProbeCfg, Prober};

const T0: i64 = 1_797_000_000_000;

/// A fresh folder per call: tests run side by side, so two callers with the
/// same name must never share one (the USB tests raced on macOS).
fn tmp(name: &str) -> PathBuf {
    static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let d = std::env::temp_dir().join(format!("tentacle-pr-{}-{name}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn put(root: &Path, rel: &str, text: &str) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

/// A `systemctl` that answers `show --property=X --value -- UNIT` from a
/// table: `failed.service` is failed, `fine.service` is active, the rest
/// inactive.
fn fake_systemctl(dir: &Path) -> String {
    let p = dir.join("systemctl");
    let script = "#!/bin/sh\n\
        for a in \"$@\"; do last=\"$a\"; done\n\
        case \"$*\" in\n\
          *NRestarts*) echo 7; exit 0;;\n\
          *SubState*) case \"$last\" in loop.service) echo auto-restart;; *) echo start;; esac; exit 0;;\n\
        esac\n\
        case \"$last\" in\n\
          failed.service) echo failed;;\n\
          loop.service|starting.service) echo activating;;\n\
          reload.service) echo reloading;;\n\
          fine.service) echo active;;\n\
          hang.service) sleep 30;;\n\
          *) echo inactive;;\n\
        esac\n";
    std::fs::write(&p, script).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    // started once here, without a limit: the first start of a new script
    // can take longer than the probe's limit on a busy Mac (FT-1880). Just
    // written, it may still be held open by another thread's fork.
    for _ in 0..100 {
        if std::process::Command::new(&p).output().is_ok() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    p.to_string_lossy().into_owned()
}

fn cfg(root: &Path) -> ProbeCfg {
    ProbeCfg {
        systemctl: fake_systemctl(root),
        docker_socket: root.join("docker.sock"),
        root: root.to_path_buf(),
        proc_root: root.join("proc"),
        sys_root: root.join("sys"),
    }
}

fn prober(root: &Path) -> Prober {
    Prober::new(cfg(root), Facts::default())
}

#[test]
fn unit_checks_read_systemd_and_a_hung_systemctl_is_not_answered() {
    let d = tmp("units");
    let p = prober(&d);
    assert_eq!(p.answer("unit_failed:failed.service", T0), Some(true));
    assert_eq!(p.answer("unit_failed:fine.service", T0), Some(false));
    assert_eq!(p.answer("unit_active:fine.service", T0), Some(true));
    // the lifetime count (7) says nothing without history (FT-1566)
    assert_eq!(p.answer("unit_restarts_above:fine.service:5", T0), None);
    // not a unit name, a check nobody knows, a bad argument
    assert_eq!(p.answer("unit_failed:memory", T0), None);
    assert_eq!(p.answer("no_such_check:x", T0), None);
    assert_eq!(p.answer("unit_failed:a;b.service", T0), None);
    // no systemctl at all (a device without systemd)
    let mut c = cfg(&d);
    c.systemctl = d.join("nope").to_string_lossy().into_owned();
    assert_eq!(
        Prober::new(c, Facts::default()).answer("unit_failed:failed.service", T0),
        None
    );
}

#[test]
fn a_unit_that_is_still_changing_state_is_never_read_as_gone() {
    let d = tmp("changing");
    let p = prober(&d);
    // a crash loop is failed
    assert_eq!(p.answer("unit_failed:loop.service", T0), Some(true));
    // starting for the first time, or reloading: not answered
    assert_eq!(p.answer("unit_failed:starting.service", T0), None);
    assert_eq!(p.answer("unit_failed:reload.service", T0), None);
    assert_eq!(p.answer("unit_active:starting.service", T0), None);
    assert_eq!(p.answer("unit_active:reload.service", T0), None);
    // and the pipeline makes no "already gone" record of a crash loop
    let mut p = pipe(&d);
    let o = p.process(failed("loop.service", T0), T0);
    let w = plan_of(&o, "unit_failed").expect("a plan");
    assert_eq!(w.preconditions[0].outcome, CheckOutcome::Passed);
    assert!(w.actions.iter().any(|a| a.verb == "restart_unit"));
    let o = p.process(failed("starting.service", T0 + 1000), T0 + 1000);
    let w = plan_of(&o, "unit_failed").expect("a plan");
    assert_eq!(w.preconditions[0].outcome, CheckOutcome::NotRun);
    assert!(
        w.actions.iter().all(|a| a.verb != "record"),
        "{:?}",
        w.actions
    );
}

#[test]
fn after_a_timeout_nothing_is_started_for_a_while() {
    let d = tmp("breaker");
    let p = prober(&d);
    let t = std::time::Instant::now();
    // the hung systemctl costs one time limit
    assert_eq!(p.answer("unit_failed:hang.service", T0), None);
    let first = t.elapsed();
    assert!(first < std::time::Duration::from_secs(10));
    // then many different checks cost nothing: no program is started, and
    // none is answered, until the breaker closes
    let t = std::time::Instant::now();
    for i in 0..20 {
        assert_eq!(p.answer(&format!("unit_failed:other{i}.service"), T0), None);
    }
    assert!(
        t.elapsed() < std::time::Duration::from_secs(1),
        "{:?}",
        t.elapsed()
    );
    // files are still read: the breaker is for programs
    put(
        &d,
        "proc/meminfo",
        "MemTotal: 1000 kB\nMemAvailable: 200 kB\n",
    );
    assert_eq!(p.answer("memory_used_above:70", T0), Some(true));
}

#[test]
fn a_hung_program_is_stopped_at_the_time_limit() {
    let d = tmp("hang");
    let p = prober(&d);
    let t = std::time::Instant::now();
    assert_eq!(p.answer("unit_failed:hang.service", T0), None);
    assert!(t.elapsed() < std::time::Duration::from_secs(10));
}

#[test]
fn the_prober_never_starts_more_than_its_budget_in_a_minute() {
    let d = tmp("budget");
    let p = prober(&d);
    let mut answered = 0;
    for i in 0..60 {
        if p.answer(&format!("unit_failed:u{i}.service"), T0).is_some() {
            answered += 1;
        }
    }
    assert_eq!(answered, tentacle::probe::MAX_SPAWNS_PER_MIN);
}

#[test]
fn file_checks_mounts_reboot_devices_memory_and_heat() {
    let d = tmp("files");
    put(
        &d,
        "proc/self/mountinfo",
        "36 1 8:1 / /mnt/media rw,relatime - ext4 /dev/sdb1 rw\n\
         37 1 8:2 / /mnt/ro\\040dir ro,relatime - ext4 /dev/sdc1 ro\n\
         38 1 8:3 / /mnt/safe ro,relatime - ext4 /dev/sdd1 rw\n\
         39 1 8:4 / /mnt/dead rw,relatime - ext4 /dev/sde1 ro\n",
    );
    put(
        &d,
        "proc/meminfo",
        "MemTotal: 1000 kB\nMemFree: 100 kB\nMemAvailable: 200 kB\n",
    );
    put(&d, "sys/class/thermal/thermal_zone0/temp", "71500\n");
    std::fs::create_dir_all(d.join("var/lib/dpkg")).unwrap();
    let p = prober(&d);
    assert_eq!(p.answer("mount_missing:/mnt/media", T0), Some(false));
    assert_eq!(p.answer("mount_missing:/mnt/gone", T0), Some(true));
    assert_eq!(p.answer("mount_present:/mnt/media", T0), Some(true));
    assert_eq!(p.answer("mount_writable:/mnt/media", T0), Some(true));
    assert_eq!(p.answer("mount_readonly:/mnt/media", T0), Some(false));
    // read-only only on the mount, as the sandbox makes every disk (FT-1574)
    assert_eq!(p.answer("mount_readonly:/mnt/safe", T0), Some(false));
    assert_eq!(p.answer("mount_readonly:/mnt/dead", T0), Some(true));
    assert_eq!(p.answer("memory_used_above:70", T0), Some(true));
    assert_eq!(p.answer("memory_used_above:90", T0), Some(false));
    assert_eq!(p.answer("temperature_above:70", T0), Some(true));
    assert_eq!(p.answer("temperature_above:80", T0), Some(false));
    // Debian family without the file: not required; with it: required
    assert_eq!(p.answer("reboot_required:yes", T0), Some(false));
    put(&d, "run/reboot-required", "");
    let p = prober(&d);
    assert_eq!(p.answer("reboot_required:yes", T0), Some(true));
    // no mount table: not answered
    let e = tmp("nomounts");
    assert_eq!(prober(&e).answer("mount_missing:/mnt/media", T0), None);
    // a device that is not Debian family: no file means nothing
    assert_eq!(prober(&e).answer("reboot_required:yes", T0), None);
}

#[test]
fn block_devices_are_looked_up_by_uuid_only() {
    let d = tmp("blk");
    std::fs::create_dir_all(d.join("dev/disk/by-uuid")).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink("../../sdb1", d.join("dev/disk/by-uuid/AAAA-1111")).unwrap();
    let p = prober(&d);
    assert_eq!(p.answer("block_device_present:AAAA-1111", T0), Some(true));
    assert_eq!(p.answer("block_device_absent:AAAA-1111", T0), Some(false));
    assert_eq!(p.answer("block_device_absent:BBBB-2222", T0), Some(true));
    assert_eq!(p.answer("block_device_present:../x", T0), None);
}

#[test]
fn update_checks_come_from_the_packages_poll_while_it_is_fresh() {
    let d = tmp("pkg");
    let facts = Facts::default();
    let p = Prober::new(cfg(&d), facts.clone());
    assert_eq!(
        p.answer("security_updates_pending:1", T0),
        None,
        "no poll yet"
    );
    facts.set("security", T0 - 1000, 3);
    let p = Prober::new(cfg(&d), facts.clone());
    assert_eq!(p.answer("security_updates_pending:1", T0), Some(true));
    assert_eq!(p.answer("security_updates_pending:5", T0), Some(false));
    // a poll from two days ago says nothing
    let old = Facts::default();
    old.set("security", T0 - 2 * 86_400_000, 3);
    assert_eq!(
        Prober::new(cfg(&d), old).answer("security_updates_pending:1", T0),
        None
    );
}

#[cfg(unix)]
#[test]
fn container_checks_read_docker_and_a_missing_container_is_not_answered() {
    use std::os::unix::net::UnixListener;
    let d = tmp("docker");
    let sock = d.join("docker.sock");
    let l = UnixListener::bind(&sock).unwrap();
    std::thread::spawn(move || {
        for s in l.incoming().flatten().take(16) {
            let mut s = s;
            let mut buf = [0u8; 2048];
            let n = s.read(&mut buf).unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]).into_owned();
            let body = if req.contains("/containers/stopped_one/json") {
                Some(r#"{"State":{"Status":"exited"}}"#)
            } else if req.contains("/containers/restarting_one/json") {
                Some(r#"{"State":{"Status":"restarting"}}"#)
            } else if req.contains("/containers/booting_one/json") {
                Some(r#"{"State":{"Status":"running","Health":{"Status":"starting"}}}"#)
            } else if req.contains("/containers/sick_one/json") {
                Some(r#"{"State":{"Status":"running","Health":{"Status":"unhealthy"}}}"#)
            } else {
                None
            };
            let reply = match body {
                Some(b) => format!("HTTP/1.0 200 OK\r\nContent-Type: application/json\r\n\r\n{b}"),
                None => "HTTP/1.0 404 Not Found\r\n\r\n{}".to_string(),
            };
            let _ = s.write_all(reply.as_bytes());
        }
    });
    let p = prober(&d);
    assert_eq!(p.answer("container_stopped:stopped_one", T0), Some(true));
    assert_eq!(p.answer("container_running:stopped_one", T0), Some(false));
    assert_eq!(p.answer("container_unhealthy:sick_one", T0), Some(true));
    assert_eq!(p.answer("container_stopped:sick_one", T0), Some(false));
    // a missing container may be recreated a moment later: never "not
    // stopped", "not unhealthy" or "not running", only not answered
    for c in [
        "container_stopped",
        "container_running",
        "container_unhealthy",
        "container_healthy",
    ] {
        assert_eq!(p.answer(&format!("{c}:no_such"), T0), None, "{c}");
    }
    // still changing: not answered either
    assert_eq!(p.answer("container_stopped:restarting_one", T0), None);
    assert_eq!(p.answer("container_running:restarting_one", T0), None);
    assert_eq!(p.answer("container_unhealthy:booting_one", T0), None);
    assert_eq!(p.answer("container_healthy:booting_one", T0), None);
    // no health check: not answered
    assert_eq!(p.answer("container_unhealthy:stopped_one", T0), None);
    // a name that could climb out of the path is not asked about
    assert_eq!(p.answer("container_stopped:a/b", T0), None);
    // no socket: not answered
    let e = tmp("nodocker");
    assert_eq!(prober(&e).answer("container_stopped:stopped_one", T0), None);
}

// ---------- the pipeline ----------

fn pipe(root: &Path) -> Pipeline {
    let mut s = Settings::new("DV-0");
    s.prober = Some(prober(root));
    Pipeline::new(s, 0).unwrap()
}

fn failed(unit: &str, t_ms: i64) -> Event {
    Event::new(
        "DV-0",
        Source::Systemd,
        t_ms,
        Severity::Error,
        format!("{unit}: Failed with result 'exit-code'."),
    )
    .with_unit(unit)
}

fn plan_of(o: &[Out], pb: &str) -> Option<kora_core::WouldHave> {
    o.iter().find_map(|x| match x {
        Out::WouldHave(w) if w.playbook == pb => Some(w.clone()),
        _ => None,
    })
}

fn event_of(o: &[Out]) -> &Event {
    o.iter()
        .find_map(|x| match x {
            Out::Event(e) => Some(e),
            Out::WouldHave(_) => None,
        })
        .unwrap()
}

#[test]
fn the_pipeline_answers_the_checks_stamps_them_and_plans_from_them() {
    let d = tmp("pipe");
    let mut p = pipe(&d);
    // still failed: the check passes and the plan holds the fix
    let o = p.process(failed("failed.service", T0), T0);
    let w = plan_of(&o, "unit_failed").expect("a plan");
    assert_eq!(w.preconditions[0].outcome, CheckOutcome::Passed);
    assert!(w.actions.iter().any(|a| a.verb == "restart_unit"));
    let stamped = decode_checks(event_of(&o).field(FIELD_CHECKS), T0);
    assert_eq!(stamped.get("unit_failed:failed.service"), Some(&true));
    // already recovered: the check fails, so a record and no fix
    let o = p.process(failed("fine.service", T0 + 1000), T0 + 1000);
    let w = plan_of(&o, "unit_failed").expect("a plan");
    assert_eq!(w.preconditions[0].outcome, CheckOutcome::Failed);
    assert_eq!(w.actions.len(), 1);
    assert_eq!(w.actions[0].verb, "record");
    let stamped = decode_checks(event_of(&o).field(FIELD_CHECKS), T0 + 1000);
    assert_eq!(stamped.get("unit_failed:fine.service"), Some(&false));
}

#[test]
fn a_check_that_cannot_be_answered_stays_not_run() {
    let d = tmp("pipe-none");
    let mut s = Settings::new("DV-0");
    let mut c = cfg(&d);
    c.systemctl = d.join("nope").to_string_lossy().into_owned();
    s.prober = Some(Prober::new(c, Facts::default()));
    let mut p = Pipeline::new(s, 0).unwrap();
    let o = p.process(failed("failed.service", T0), T0);
    let w = plan_of(&o, "unit_failed").expect("a plan");
    assert_eq!(w.preconditions[0].outcome, CheckOutcome::NotRun);
    assert!(!w.ready());
    assert!(event_of(&o).field(FIELD_CHECKS).is_none());
}

#[test]
fn a_log_line_cannot_set_the_check_answers() {
    let d = tmp("pipe-forge");
    let mut p = pipe(&d);
    // the line claims the unit is failed; the device says it is fine
    let forged = failed("fine.service", T0)
        .with_field(FIELD_CHECKS, format!("t={T0};unit_failed:fine.service|y"));
    let o = p.process(forged, T0);
    let w = plan_of(&o, "unit_failed").expect("a plan");
    assert_eq!(w.preconditions[0].outcome, CheckOutcome::Failed);
    // and with no prober at all, a forged field is simply removed
    let mut s = Settings::new("DV-0");
    s.prober = None;
    let mut p = Pipeline::new(s, 0).unwrap();
    let forged = failed("fine.service", T0)
        .with_field(FIELD_CHECKS, format!("t={T0};unit_failed:fine.service|n"));
    let o = p.process(forged, T0);
    assert!(event_of(&o).field(FIELD_CHECKS).is_none());
    let w = plan_of(&o, "unit_failed").expect("a plan");
    assert_eq!(w.preconditions[0].outcome, CheckOutcome::NotRun);
}

// ---------- the 12-18 USB case, replayed ----------

fn kmsg(msg: &str, t: i64) -> Event {
    Event::new("DV-0", Source::Kmsg, t, Severity::Error, msg)
}

/// A fake `/sys` with two USB drives: sdb1 on port 2-1, sdc1 on port 2-2,
/// and an internal disk that is not on USB.
fn usb_sys(root: &Path) {
    for (name, port) in [("sdb1", "2-1"), ("sdc1", "2-2")] {
        let disk = &name[..3];
        let dev = root.join(format!(
            "sys/devices/pci0000:00/0000:00:14.0/usb2/{port}/{port}:1.0/host6/target6:0:0/6:0:0:0/block/{disk}/{name}"
        ));
        std::fs::create_dir_all(&dev).unwrap();
        let class = root.join("sys/class/block");
        std::fs::create_dir_all(&class).unwrap();
        std::os::unix::fs::symlink(&dev, class.join(name)).unwrap();
    }
    let sda = root
        .join("sys/devices/pci0000:00/0000:00:17.0/ata1/host0/target0:0:0/0:0:0:0/block/sda/sda1");
    std::fs::create_dir_all(&sda).unwrap();
    std::os::unix::fs::symlink(&sda, root.join("sys/class/block/sda1")).unwrap();
}

fn usb_pipe() -> Pipeline {
    let d = tmp("usb");
    usb_sys(&d);
    let mut s = Settings::new("DV-0");
    s.roles.insert("media_drive".to_string());
    s.sys_root = Some(d.join("sys"));
    Pipeline::new(s, 0).unwrap()
}

fn usb_disconnect(t: i64) -> Event {
    usb_disconnect_of("2-1", t)
}

fn usb_disconnect_of(port: &str, t: i64) -> Event {
    kmsg(&format!("usb {port}: USB disconnect, device number 3"), t)
        .with_field("uuid", "0000-TEST")
        .with_field("mount", "/mnt/media")
        .with_field("label", "media")
}

#[test]
fn a_usb_disconnect_after_a_clean_unmount_gives_no_plan() {
    let mut p = usb_pipe();
    p.process(
        kmsg("EXT4-fs (sdb1): unmounting filesystem 0000-TEST.", T0),
        T0,
    );
    let o = p.process(usb_disconnect(T0 + 100_000), T0 + 100_000);
    assert!(plan_of(&o, "usb_drive_dropped").is_none());
    assert_eq!(
        event_of(&o).field(FIELD_CLEAN_REMOVAL),
        Some("yes"),
        "the event says so, for Kora's planner"
    );
}

#[test]
fn a_usb_disconnect_with_no_clean_unmount_still_gets_its_plan() {
    let mut p = usb_pipe();
    let o = p.process(usb_disconnect(T0), T0);
    assert!(plan_of(&o, "usb_drive_dropped").is_some());
    // an unmount long before does not excuse a drop
    let mut p = usb_pipe();
    p.process(kmsg("EXT4-fs (sdb1): unmounting filesystem x.", T0), T0);
    let late = T0 + 10 * 60_000;
    let o = p.process(usb_disconnect(late), late);
    assert!(plan_of(&o, "usb_drive_dropped").is_some());
}

#[test]
fn a_clean_unmount_of_one_drive_does_not_hide_the_drop_of_another() {
    let mut p = usb_pipe();
    // drive A (sdb1, port 2-1) is unmounted properly ...
    p.process(
        kmsg("EXT4-fs (sdb1): unmounting filesystem 0000-TEST.", T0),
        T0,
    );
    // ... and drive B (port 2-2) drops
    let o = p.process(usb_disconnect_of("2-2", T0 + 60_000), T0 + 60_000);
    assert!(plan_of(&o, "usb_drive_dropped").is_some());
    assert_eq!(event_of(&o).field(FIELD_CLEAN_REMOVAL), None);
    // an internal disk's unmount excuses no USB drive
    let mut p = usb_pipe();
    p.process(kmsg("EXT4-fs (sda1): unmounting filesystem x.", T0), T0);
    let o = p.process(usb_disconnect(T0 + 1000), T0 + 1000);
    assert!(plan_of(&o, "usb_drive_dropped").is_some());
    // a drive that cannot be traced excuses nothing
    let mut p = usb_pipe();
    p.process(kmsg("EXT4-fs (sdz9): unmounting filesystem x.", T0), T0);
    let o = p.process(usb_disconnect(T0 + 1000), T0 + 1000);
    assert!(plan_of(&o, "usb_drive_dropped").is_some());
    // the pair that belongs together still works, on the same port
    let mut p = usb_pipe();
    p.process(kmsg("EXT4-fs (sdc1): unmounting filesystem x.", T0), T0);
    let o = p.process(usb_disconnect_of("2-2", T0 + 1000), T0 + 1000);
    assert!(plan_of(&o, "usb_drive_dropped").is_none());
}

#[test]
fn a_forged_kernel_line_in_the_journal_does_not_excuse_a_drop() {
    // `logger -t kernel "EXT4-fs (sdb1): unmounting filesystem"`: a journal
    // line with identifier "kernel", but not the kernel's transport
    let mut p = usb_pipe();
    let fake = |msg: &str, t: i64| {
        Event::new("DV-0", Source::Journal, t, Severity::Error, msg)
            .with_field("identifier", "kernel")
            .with_field("transport", "syslog")
    };
    p.process(fake("EXT4-fs (sdb1): unmounting filesystem x.", T0), T0);
    let mut drop = fake("usb 2-1: USB disconnect, device number 3", T0 + 1000)
        .with_field("uuid", "0000-TEST")
        .with_field("mount", "/mnt/media");
    drop.source = Source::Kmsg; // the real disconnect, from the kernel
    let o = p.process(drop, T0 + 1000);
    assert!(plan_of(&o, "usb_drive_dropped").is_some());
    // and a forged disconnect cannot be excused by a real unmount either
    let mut p = usb_pipe();
    p.process(kmsg("EXT4-fs (sdb1): unmounting filesystem x.", T0), T0);
    let o = p.process(
        fake("usb 2-1: USB disconnect, device number 3", T0 + 1000),
        T0 + 1000,
    );
    assert_eq!(event_of(&o).field(FIELD_CLEAN_REMOVAL), None);
    // a journal line the journal says came from the kernel does count
    let mut p = usb_pipe();
    let k = |msg: &str, t: i64| {
        Event::new("DV-0", Source::Journal, t, Severity::Error, msg)
            .with_field("transport", "kernel")
    };
    p.process(k("EXT4-fs (sdb1): unmounting filesystem x.", T0), T0);
    let o = p.process(
        k("usb 2-1: USB disconnect, device number 3", T0 + 1000),
        T0 + 1000,
    );
    assert_eq!(event_of(&o).field(FIELD_CLEAN_REMOVAL), Some("yes"));
}

#[test]
fn a_log_line_cannot_say_the_removal_was_clean() {
    let mut p = usb_pipe();
    let forged = usb_disconnect(T0).with_field(FIELD_CLEAN_REMOVAL, "yes");
    let o = p.process(forged, T0);
    assert!(plan_of(&o, "usb_drive_dropped").is_some());
    assert_eq!(event_of(&o).field(FIELD_CLEAN_REMOVAL), None);
}

// ---------- the unit list in the heartbeat ----------

#[test]
fn the_unit_report_is_sent_when_changed_then_only_its_digest() {
    use tentacle::collectors::systemd::UnitInventory;
    use tentacle::unit_report::{REFRESH_MS, UnitReporter};
    let inv = UnitInventory::new(10 * 60_000);
    let mut r = UnitReporter::new(inv.clone());
    assert!(r.report(T0).is_none(), "no list yet: say nothing");
    let names: BTreeSet<String> = ["a.service", "b.timer"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    inv.set(names.clone(), T0);
    let first = r.report(T0).unwrap();
    assert_eq!(first.digest, units_digest(&names));
    assert_eq!(first.names.as_ref().unwrap().len(), 2);
    inv.set(names.clone(), T0 + 60_000);
    let second = r.report(T0 + 60_000).unwrap();
    assert_eq!(second.digest, first.digest);
    assert!(second.names.is_none(), "unchanged: the digest alone");
    // a change sends the list again
    let mut more = names.clone();
    more.insert("c.service".to_string());
    inv.set(more.clone(), T0 + 120_000);
    let third = r.report(T0 + 120_000).unwrap();
    assert_eq!(third.names.as_ref().unwrap().len(), 3);
    // a slow refresh sends it in full again
    inv.set(more, T0 + REFRESH_MS + 200_000);
    let fourth = r.report(T0 + REFRESH_MS + 200_000).unwrap();
    assert!(fourth.names.is_some());
    // a stale list is not reported
    assert!(r.report(T0 + REFRESH_MS + 200_000 + 20 * 60_000).is_none());
}

#[test]
fn the_unit_report_leaves_out_names_that_are_not_plain_units() {
    use tentacle::collectors::systemd::UnitInventory;
    use tentacle::unit_report::UnitReporter;
    let inv = UnitInventory::new(10 * 60_000);
    let mut r = UnitReporter::new(inv.clone());
    let names: BTreeSet<String> = [
        "ok.service",
        "memory",
        "x y.service",
        "-bad.service",
        "pw=hunter2hunter2hunter2.service",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    inv.set(names, T0);
    let rep = r.report(T0).unwrap();
    let sent = rep.names.unwrap();
    assert!(sent.contains(&"ok.service".to_string()));
    assert!(!sent.contains(&"memory".to_string()));
    assert!(!sent.contains(&"x y.service".to_string()));
    assert!(!sent.contains(&"-bad.service".to_string()));
    // a heartbeat made from it passes the receiving side's own check
    let hb_units = kora_core::reality::UnitReport {
        digest: rep.digest,
        names: Some(sent),
    };
    assert!(hb_units.check().is_ok());
}

#[test]
fn the_full_unit_list_is_sent_again_after_the_clock_is_set_back() {
    use tentacle::collectors::systemd::UnitInventory;
    use tentacle::unit_report::{REFRESH_MS, UnitReporter};
    let inv = UnitInventory::new(10 * 60_000);
    let mut r = UnitReporter::new(inv.clone());
    let names: BTreeSet<String> = ["a.service".to_string()].into();
    let ahead = T0 + 48 * 3_600_000;
    inv.set(names.clone(), ahead);
    assert!(r.report(ahead).unwrap().names.is_some());
    inv.set(names.clone(), T0);
    assert!(r.report(T0).unwrap().names.is_some());
    // then on its interval again
    inv.set(names.clone(), T0 + 60_000);
    assert!(r.report(T0 + 60_000).unwrap().names.is_none());
    inv.set(names, T0 + REFRESH_MS);
    assert!(r.report(T0 + REFRESH_MS).unwrap().names.is_some());
}

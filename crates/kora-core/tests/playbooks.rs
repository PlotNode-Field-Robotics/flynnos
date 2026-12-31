//! kora-core: the starter pack (one test per playbook on a synthetic log
//! line), playbook loading, the planner, hostile input and a property-style
//! fuzz test with a small hand-rolled generator. All data is synthetic.

use std::collections::BTreeSet;

use kora_core::detect::{Finding, Quiet};
use kora_core::drain::Drain;
use kora_core::pack;
use kora_core::planner::{MAX_TRACKS, PlanContext, PlannerState, SuppressReason, Track};
use kora_core::playbook::{self, ACTION_VERBS};
use kora_core::scrub::Scrubber;
use kora_core::wire::{CheckOutcome, Event, Mode, Severity, Source, safe_arg};
use kora_core::{Planner, glob};

const DEV: &str = "DV-13";
const T0: i64 = 1_797_000_000_000;

fn ev(src: Source, msg: &str) -> Event {
    Event::new(DEV, src, T0, Severity::Error, msg)
}

fn roles(r: &[&str]) -> BTreeSet<String> {
    r.iter().map(|s| s.to_string()).collect()
}

fn ctx_at(now_ms: i64, r: &[&str]) -> PlanContext {
    PlanContext {
        now_ms,
        roles: roles(r),
        ..PlanContext::default()
    }
}

fn planner() -> Planner {
    Planner::starter().expect("the starter pack loads")
}

/// The playbook matches the event, plans in its own mode, and every action
/// is on the allowlist.
fn check_case(id: &str, event: Event, r: &[&str]) {
    let mut p = planner();
    let ctx = ctx_at(T0, r);
    assert!(event.check().is_ok(), "{id}: the test event is valid");
    let m = p.matching(&event, &ctx);
    assert!(
        m.contains(&id),
        "{id} should match {:?}; matched {m:?}",
        event.message
    );
    let mode = p
        .playbooks()
        .iter()
        .find(|pb| pb.id == id)
        .map(|pb| pb.mode)
        .expect("in the pack");
    let out = p.plan(&event, &ctx);
    let plan = out
        .plans
        .iter()
        .find(|w| w.playbook == id)
        .unwrap_or_else(|| panic!("{id}: no plan"));
    assert_eq!(plan.mode, mode);
    assert_eq!(plan.attempt, 1);
    assert!(!plan.escalated);
    assert!(!plan.actions.is_empty(), "{id}: no actions");
    for a in &plan.actions {
        assert!(ACTION_VERBS.contains(&a.verb.as_str()), "{id}: {a}");
    }
}

/// One case: a module named after the playbook holding its event, the
/// roles it needs and the test (so other tests can reuse the event).
macro_rules! case {
    ($id:ident, $event:expr) => {
        case!($id, $event, &[]);
    };
    ($id:ident, $event:expr, $roles:expr) => {
        #[allow(non_snake_case)]
        mod $id {
            #[allow(unused_imports)]
            use super::*;

            pub fn event() -> Event {
                $event
            }

            pub fn roles() -> &'static [&'static str] {
                $roles
            }

            #[test]
            fn matches_and_plans() {
                check_case(stringify!($id), event(), roles());
            }
        }
    };
}

fn usb_drop() -> Event {
    ev(Source::Kmsg, "usb 2-1: USB disconnect, device number 3")
        .with_field("uuid", "0000-TEST")
        .with_field("mount", "/mnt/media")
        .with_field("label", "media")
}

fn burst(mut e: Event, n: u64) -> Event {
    e.count = n;
    e
}

// Home Assistant.
case!(
    ha_supervisor_issue,
    ev(
        Source::App,
        "Home Assistant Supervisor reports the issue free_space"
    )
    .with_field("check", "ha_supervisor")
    .with_field("subject", "issue/free_space")
);

case!(
    ha_update_waiting,
    ev(Source::App, "2 Home Assistant updates waiting")
        .with_field("check", "ha_update")
        .with_field("subject", "updates")
);

// Storage.
case!(usb_drive_dropped, usb_drop(), &["media_drive"]);
case!(
    fs_readonly,
    ev(
        Source::Kmsg,
        "EXT4-fs (sdb1): Remounting filesystem read-only"
    )
    .with_field("mount", "/mnt/media")
);
case!(
    disk_filling_trend,
    Finding::Trend {
        metric: "disk_used_pct".into(),
        subject: "/mnt/media".into(),
        threshold: 100.0,
        eta_ms: 3 * 86_400_000,
    }
    .to_event(DEV, T0)
);
case!(
    updates_check_broken,
    ev(
        Source::Packages,
        "this device can't check for updates (apt-get failed)"
    )
    .with_field("standing", "updates_check")
    .with_field("state", "waiting")
    .with_field("why", "apt-get -s upgrade failed (exit 100)")
);
case!(
    smart_unreadable,
    ev(
        Source::Smart,
        "smartctl cannot check the drives: /dev/sdb: Permission denied"
    )
    .with_field("standing", "smartctl")
    .with_field("state", "waiting")
);
case!(
    smart_worsening,
    ev(
        Source::Smart,
        "Device: /dev/sdb [SAT], SMART Prefailure Attribute: 5 Reallocated_Sector_Ct changed from 100 to 98"
    )
    .with_field("device_path", "/dev/sdb")
);
case!(
    ext4_errors,
    ev(
        Source::Kmsg,
        "EXT4-fs error (device sdb1): ext4_find_entry:1455: inode #2: comm ls: reading directory lblock 0"
    )
);
case!(
    mount_missing,
    ev(
        Source::Systemd,
        "Failed to mount mnt-media.mount - /mnt/media."
    )
    .with_unit("mnt-media.mount")
    .with_field("mount", "/mnt/media")
    .with_field("uuid", "0000-TEST")
);
case!(
    disk_io_errors,
    ev(
        Source::Kmsg,
        "I/O error, dev sdb, sector 123456 op 0x0:(READ) flags 0x0 phys_seg 1 prio class 0"
    )
);
case!(
    usb_reset,
    ev(
        Source::Kmsg,
        "usb 2-1: reset high-speed USB device number 3 using xhci_hcd"
    )
);
// Memory and CPU.
case!(
    oom_kill,
    ev(
        Source::Kmsg,
        "Out of memory: Killed process 4242 (jellyfin) total-vm:4194304kB, anon-rss:2097152kB"
    )
);
case!(
    memory_leak_trend,
    Finding::Trend {
        metric: "mem_used_pct".into(),
        subject: "jellyfin.service".into(),
        threshold: 95.0,
        eta_ms: 86_400_000,
    }
    .to_event(DEV, T0)
);
case!(
    mce_edac,
    ev(
        Source::Kmsg,
        "EDAC MC0: 1 CE memory read error on CPU_SrcID#0_Ha#0_Chan#1_DIMM#0 (channel:1 slot:0 page:0x12345)"
    )
);
case!(
    mce_hardware_error,
    ev(
        Source::Kmsg,
        "mce: [Hardware Error]: Machine check events logged"
    )
);
case!(
    segfault_burst,
    burst(
        ev(
            Source::Kmsg,
            "jellyfin[4242]: segfault at 0 ip 00007f3a2b1c0000 sp 00007ffd5e4f0000 error 4 in libc.so.6"
        ),
        7
    )
);
case!(
    thermal_throttle,
    ev(
        Source::Kmsg,
        "CPU0: Core temperature above threshold, cpu clock throttled (total events = 1)"
    )
);
// Services.
case!(
    unit_failed,
    ev(
        Source::Systemd,
        "jellyfin.service: Failed with result 'exit-code'."
    )
    .with_unit("jellyfin.service")
);
case!(
    restart_loop,
    ev(
        Source::Systemd,
        "sonarr.service: Start request repeated too quickly."
    )
    .with_unit("sonarr.service")
);
// PiKVM.
case!(
    kvmd_down,
    ev(
        Source::Systemd,
        "kvmd-otg.service: Failed with result 'exit-code'."
    )
    .with_unit("kvmd-otg.service"),
    &["pikvm"]
);
case!(
    msd_filling,
    {
        let mut e = ev(Source::Metrics, "disk /var/lib/kvmd/msd is 93.5% full")
            .with_field("mount", "/var/lib/kvmd/msd")
            .with_field("used_pct", "93.5");
        e.severity = Severity::Warning;
        e
    },
    &["pikvm"]
);

#[test]
fn pikvm_playbooks_need_the_role_and_a_real_problem() {
    let p = planner();
    let failed = ev(
        Source::Systemd,
        "kvmd.service: Failed with result 'exit-code'.",
    )
    .with_unit("kvmd.service");
    assert!(!p.matching(&failed, &ctx_at(T0, &[])).contains(&"kvmd_down"));
    let mut left = ev(Source::Systemd, "unit left the failed state").with_unit("kvmd.service");
    left.severity = Severity::Notice;
    assert!(
        !p.matching(&left, &ctx_at(T0, &["pikvm"]))
            .contains(&"kvmd_down")
    );
    let mut back = ev(
        Source::Metrics,
        "disk /var/lib/kvmd/msd is back under 90% full",
    )
    .with_field("mount", "/var/lib/kvmd/msd");
    back.severity = Severity::Notice;
    assert!(
        !p.matching(&back, &ctx_at(T0, &["pikvm"]))
            .contains(&"msd_filling")
    );
    let mut root = ev(Source::Metrics, "disk / is 95% full").with_field("mount", "/");
    root.severity = Severity::Warning;
    assert!(
        !p.matching(&root, &ctx_at(T0, &["pikvm"]))
            .contains(&"msd_filling")
    );
}
case!(
    container_unhealthy,
    ev(Source::Docker, "container health_status: unhealthy").with_container("sonarr")
);
case!(
    expected_missing,
    ev(
        Source::App,
        "unit x.service has not been running for 10 minutes"
    )
    .with_field("expected", "missing")
    .with_field("item", "unit x.service")
);
case!(
    container_died,
    ev(Source::Docker, "container die exitCode=137").with_container("radarr")
);
case!(
    timer_missed,
    Finding::Silent {
        quiet: Quiet {
            template: "t-fstrim".into(),
            last_ms: T0 - 30 * 86_400_000,
            expected_gap_ms: 7 * 86_400_000,
            quiet_ms: 30 * 86_400_000,
        },
        unit: Some("fstrim.timer".into()),
    }
    .to_event(DEV, T0)
);
case!(
    backup_silent,
    Finding::Silent {
        quiet: Quiet {
            template: "t-backup".into(),
            last_ms: T0 - 3 * 86_400_000,
            expected_gap_ms: 86_400_000,
            quiet_ms: 3 * 86_400_000,
        },
        unit: Some("restic-backup.service".into()),
    }
    .to_event(DEV, T0)
);
case!(
    disk_full,
    ev(Source::Metrics, "disk / is 91% full")
        .with_field("condition", "disk_full")
        .with_field("subject", "/")
        .with_field("state", "over")
);
case!(
    memory_short,
    ev(Source::Metrics, "memory short: 95% in use")
        .with_field("condition", "memory_short")
        .with_field("subject", "memory")
        .with_field("state", "over")
);
case!(
    timers_unread,
    ev(Source::Metrics, "cannot read the timers")
        .with_field("condition", "timers_unread")
        .with_field("subject", "timers")
        .with_field("state", "over")
);
// Updates.
case!(
    security_updates_waiting,
    ev(
        Source::Packages,
        "12 updates can be applied immediately. 5 of these updates are standard security updates."
    )
);
case!(
    reboot_needed,
    ev(Source::Packages, "*** System restart required ***")
);
case!(
    dpkg_interrupted,
    ev(
        Source::Packages,
        "E: dpkg was interrupted, you must manually run 'dpkg --configure -a' to correct the problem."
    )
);
case!(
    held_packages,
    ev(
        Source::Packages,
        "The following packages have been kept back:"
    )
);
case!(
    apt_sources_broken,
    ev(
        Source::Packages,
        "E: The repository 'http://deb.example.invalid/debian trixie Release' does not have a Release file."
    )
);
// Security.
case!(
    sudo_denied,
    ev(
        Source::Journal,
        "svc-demo : user NOT in sudoers ; USER=root ; COMMAND=/usr/bin/tee"
    )
    .with_field("sudo_user", "svc-demo")
);
case!(
    failed_login_burst,
    burst(
        ev(
            Source::Journal,
            "Failed password for invalid user admin from <ip4:1> port 52144 ssh2"
        )
        .with_unit("ssh.service"),
        25
    )
);
case!(
    new_ssh_key,
    ev(
        Source::App,
        "authorized_keys changed for /home/<user>/.ssh/authorized_keys: 1 key added"
    )
);
case!(
    new_sudo_user,
    ev(Source::Journal, "add 'backupbot' to group 'sudo'")
);
case!(
    login_new_network,
    ev(
        Source::Journal,
        "Accepted publickey for admin from <ip4:3> port 50022 ssh2: ED25519 SHA256:<secret>"
    )
    .with_field("network_new", "true")
);
// Network.
case!(
    link_flapping,
    burst(
        ev(Source::Kmsg, "e1000e 0000:00:1f.6 eno1: NIC Link is Down"),
        4
    )
);
case!(
    dns_failing,
    ev(
        Source::Network,
        "dns probe failed for example.org: timeout after 2000ms"
    )
);
case!(
    clock_drift,
    ev(Source::Network, "clock offset 3.2s exceeds 1s")
);
// Media.
case!(
    vpn_down_qbittorrent,
    ev(
        Source::App,
        "vpn check failed: gluetun reports the tunnel down"
    )
);
case!(
    jellyfin_down,
    ev(
        Source::App,
        "jellyfin http check failed: connection refused"
    )
);
case!(
    stream_stutter_io,
    ev(Source::App, "jellyfin playback stalled for 4s on session 7")
);
case!(
    media_maintenance,
    ev(Source::App, "maintenance window open for nuc_media").with_field("flow", "nuc_media")
);
// Tentacle.
case!(
    collector_stalled,
    ev(Source::App, "collector docker stalled for 10m").with_field("collector", "docker")
);
case!(spool_near_full, ev(Source::App, "spool at 92% full"));
case!(
    version_skew,
    ev(Source::App, "tentacle versions skewed: 0.3.1 and 0.4.0")
);
case!(
    heartbeat_missing,
    ev(Source::App, "heartbeat missing from DV-4 for 15m")
);
// Raspberry Pi.
case!(
    pi_undervoltage,
    ev(Source::Kmsg, "hwmon hwmon1: Undervoltage detected!")
);
case!(
    pi_throttled,
    ev(
        Source::Metrics,
        "Raspberry Pi firmware reports under-voltage, throttled now"
    )
    .with_field("pi", "get_throttled")
    .with_field("state", "now")
    .with_field("throttled", "0x50005")
);

#[test]
fn pi_throttled_ignores_the_cleared_notice() {
    let p = planner();
    let mut cleared = ev(
        Source::Metrics,
        "Raspberry Pi firmware no longer reports throttling",
    )
    .with_field("pi", "get_throttled")
    .with_field("state", "cleared");
    cleared.severity = Severity::Notice;
    assert!(
        !p.matching(&cleared, &ctx_at(T0, &[]))
            .contains(&"pi_throttled")
    );
}
case!(
    mmc_errors,
    ev(
        Source::Kmsg,
        "mmcblk0: error -110 sending stop command, original cmd response 0x900, card status 0x400900"
    )
);
// Understanding.
case!(
    new_template,
    Finding::NewTemplate {
        template: "t-0123456789abcdef".into(),
        text: "something <*> never seen".into(),
    }
    .to_event(DEV, T0)
);

// macOS (FT-821 M8). The events are the shapes the Mac collectors emit
// (oslog in M3; power in M4; updates, posture, disk and launchd in M5).
fn mac(src: Source, msg: &str) -> Event {
    ev(src, msg).with_field("os", "macos")
}

fn mac_kernel_panic_event() -> Event {
    mac(
        Source::Journal,
        "panic(cpu 0 caller 0xfffffe0000000000): example watchdog timeout",
    )
    .with_field("identifier", "kernel")
}

fn mac_battery_service_event() -> Event {
    let mut e = mac(
        Source::Metrics,
        "battery needs service: 71% of design capacity, 1043 cycles",
    )
    .with_field("check", "battery")
    .with_field("service", "yes");
    e.severity = Severity::Warning;
    e
}

fn mac_posture_off_event() -> Event {
    let mut e = mac(Source::Packages, "FileVault is off")
        .with_field("check", "posture")
        .with_field("state", "off")
        .with_field("setting", "filevault");
    e.severity = Severity::Warning;
    e
}

fn mac_updates_waiting_event() -> Event {
    let mut e = mac(
        Source::Packages,
        "3 macOS updates waiting, 1 needs a restart",
    )
    .with_field("check", "softwareupdate")
    .with_field("state", "waiting");
    e.severity = Severity::Notice;
    e
}

fn mac_smart_failing_event() -> Event {
    mac(Source::Smart, "disk0 SMART status: Failing")
        .with_field("check", "diskutil")
        .with_field("smart", "Failing")
}

fn mac_launchd_crash_loop_event() -> Event {
    mac(
        Source::Systemd,
        "launchd job crash loop: 6 runs in 10m, last exit 1",
    )
    .with_unit("com.example.helper")
    .with_field("check", "launchd")
    .with_field("state", "crash_loop")
}

case!(mac_kernel_panic, mac_kernel_panic_event());
case!(mac_battery_service, mac_battery_service_event());
case!(mac_posture_off, mac_posture_off_event());
case!(mac_updates_waiting, mac_updates_waiting_event());
case!(mac_smart_failing, mac_smart_failing_event());
case!(mac_launchd_crash_loop, mac_launchd_crash_loop_event());

/// Each Mac event matches its own playbook and nothing else (no Linux
/// playbook with a fix in it, such as apt or restart_unit, plans for a
/// Mac); and every Mac playbook only records, alerts and opens tickets.
#[test]
fn mac_events_match_only_their_mac_playbook_and_only_record() {
    let p = planner();
    let ctx = ctx_at(T0, &[]);
    for (id, e) in [
        ("mac_kernel_panic", mac_kernel_panic_event()),
        ("mac_battery_service", mac_battery_service_event()),
        ("mac_posture_off", mac_posture_off_event()),
        ("mac_updates_waiting", mac_updates_waiting_event()),
        ("mac_smart_failing", mac_smart_failing_event()),
        ("mac_launchd_crash_loop", mac_launchd_crash_loop_event()),
    ] {
        assert_eq!(p.matching(&e, &ctx), [id], "{:?}", e.message);
    }
    for pb in p.playbooks().iter().filter(|pb| pb.id.starts_with("mac_")) {
        assert_eq!(pb.mode, Mode::Warn, "{}", pb.id);
        for s in pb.remedy.iter().chain(&pb.escalate) {
            assert!(
                ["record", "alert", "ticket"].contains(&s.verb.as_str()),
                "{}: {s}",
                pb.id
            );
        }
        assert!(pb.pause.is_empty(), "{}", pb.id);
    }
    // The same lines from a Linux box (no os = macos) match no Mac playbook.
    let mut linux = mac_kernel_panic_event();
    linux.fields.remove("os");
    assert!(
        !p.matching(&linux, &ctx)
            .iter()
            .any(|id| id.starts_with("mac_"))
    );
}

/// FT-1160: mount_missing keys on the unit and the severity, not on one
/// wording, so other systemd versions, distros, locales and prefixes still match.
#[test]
fn mount_missing_survives_other_wording() {
    let p = planner();
    let ctx = ctx_at(T0, &[]);
    for msg in [
        "Failed to mount mnt-media.mount - /mnt/media.",
        "Failed to mount /mnt/media.",
        "Failed to start unit mnt-media.mount: /mnt/media.",
        "Oct 24 12:34:56 host systemd[1]: Failed to mount mnt-media.mount - /mnt/media.",
        "Dependency failed for /mnt/media.",
        "mnt-media.mount: Mount process exited, code=exited, status=32/n/a",
        "Einhaengen von /mnt/media fehlgeschlagen.",
    ] {
        let e = ev(Source::Systemd, msg)
            .with_unit("mnt-media.mount")
            .with_field("mount", "/mnt/media");
        assert!(
            p.matching(&e, &ctx).contains(&"mount_missing"),
            "should match {msg:?}"
        );
    }
}

/// FT-1160: the wider rule stays out of the way of routine mount lines and
/// of other units.
#[test]
fn mount_missing_ignores_quiet_lines_and_other_units() {
    let p = planner();
    let ctx = ctx_at(T0, &[]);
    let quiet =
        |sev, msg: &str, unit: &str| Event::new(DEV, Source::Systemd, T0, sev, msg).with_unit(unit);
    for e in [
        quiet(Severity::Info, "Mounted /mnt/media.", "mnt-media.mount"),
        quiet(
            Severity::Warning,
            "mnt-media.mount: Directory /mnt/media to mount over is not empty, mounting anyway.",
            "mnt-media.mount",
        ),
        quiet(
            Severity::Error,
            "Failed to mount /mnt/media.",
            "media-sync.service",
        ),
        Event::new(
            DEV,
            Source::Journal,
            T0,
            Severity::Error,
            "Failed to mount /mnt/media.",
        )
        .with_unit("mnt-media.mount"),
    ] {
        assert!(
            !p.matching(&e, &ctx).contains(&"mount_missing"),
            "should not match {:?} ({:?})",
            e.message,
            e.unit
        );
    }
}

// FT-1171: the twelve failures Forge found the pack missed. Lines are
// synthetic and use documentation addresses only.
case!(
    alpine_repo_unreachable,
    ev(
        Source::Journal,
        "WARNING: updating and opening http://192.0.2.40/alpine/v3.25/main: IO ERROR"
    )
);
case!(
    alpine_pkg_missing,
    ev(
        Source::Journal,
        "ERROR: unable to select packages: pg-not-a-real-package (no such package)"
    )
);
case!(
    apk_untrusted_key,
    ev(
        Source::Journal,
        "ERROR: http://192.0.2.40/alpine/v3.25/main: UNTRUSTED signature"
    )
);
case!(
    openrc_respawn_loop,
    ev(
        Source::Journal,
        "supervise-daemon: pg-api respawning too fast, stopping"
    )
);
case!(
    openrc_service_crashed,
    ev(Source::Journal, " * status: crashed")
);
case!(
    pacman_db_locked,
    ev(
        Source::Journal,
        "error: failed to init transaction (unable to lock database)"
    )
);
case!(
    pacman_keyring_error,
    ev(
        Source::Journal,
        "error: pg-pkg: signature from \"Synthetic Packager\" is unknown trust; required key missing from keyring"
    )
);
case!(
    pacman_mirror_unreachable,
    ev(
        Source::Journal,
        "error: failed retrieving file 'core.db' from 192.0.2.30 : Connection timed out"
    )
);
case!(
    service_order_cycle,
    ev(
        Source::Journal,
        "systemd[1]: pg-a.service: Found ordering cycle on pg-b.service/start"
    )
);
case!(
    conflicting_packages,
    ev(
        Source::Journal,
        "E: Error, pkgProblemResolver: conflicting packages - not installing pg-b"
    )
);
case!(
    held_package_block,
    ev(
        Source::Journal,
        "Held packages were changed and -y was used without --allow-change-held-packages"
    )
);
case!(
    clock_jump,
    ev(Source::Journal, "Clock change detected. Flushing caches.")
);

/// FT-1383: the sources the playbooks name are the ones Tentacle really gives
/// (`crates/tentacle/tests/playbook_sources.rs` goes from raw input to here).
#[test]
fn alpine_and_openrc_lines_come_as_journal_lines() {
    let p = planner();
    let ctx = ctx_at(T0, &[]);
    for (id, msg) in [
        (
            "alpine_repo_unreachable",
            "Dec 21 18:57:50 pg-ct user.notice pg-apk: WARNING: updating and opening http://192.0.2.40/alpine/v3.25/main/x86_64/APKINDEX.tar.gz: Operation timed out",
        ),
        (
            "alpine_pkg_missing",
            "Dec 21 18:57:50 pg-ct user.err pg-apk: ERROR: unable to select packages:",
        ),
        (
            "apk_untrusted_key",
            "Dec 21 18:57:50 pg-ct user.err pg-apk: ERROR: http://192.0.2.40/alpine/v3.25/main: UNTRUSTED signature",
        ),
        (
            "openrc_respawn_loop",
            "Dec 21 18:55:21 pg-ct daemon.warn supervise-daemon[441]: /usr/local/bin/pg-api, pid 442, exited with return code 3",
        ),
        (
            "openrc_service_crashed",
            "Dec 21 18:55:21 pg-ct daemon.err openrc: * status: crashed",
        ),
    ] {
        // A container's log line carries no level of its own (info), so the
        // match cannot lean on the severity.
        let mut e =
            Event::new(DEV, Source::Journal, T0, Severity::Info, msg).with_container("pg-ct");
        e.count = 2; // the first line and two repeats, as Tentacle delivers a burst
        let hits = p.matching(&e, &ctx);
        assert!(hits.contains(&id), "{id}: {hits:?}");
        let app = Event::new(DEV, Source::App, T0, Severity::Info, msg);
        assert!(!p.matching(&app, &ctx).contains(&id), "{id} as app");
    }
    // The mirror playbook needs a problem word: the success lines of the same
    // repository stay quiet.
    let ok = Event::new(
        DEV,
        Source::Journal,
        T0,
        Severity::Info,
        "Dec 21 18:58:01 pg-ct user.notice pg-apk: v3.25.1 [http://192.0.2.40/alpine/v3.25/main]",
    );
    assert!(!p.matching(&ok, &ctx).contains(&"alpine_repo_unreachable"));
}

/// FT-1383: systemd writes "Found ordering cycle" about a unit, which Tentacle
/// gives as `systemd`; the line without a unit is `journal`. Both fire.
#[test]
fn service_order_cycle_fires_from_systemd_and_journal() {
    let p = planner();
    let ctx = ctx_at(T0, &[]);
    let cyc = "pg-beta.service: Found ordering cycle: pg-alpha.service/start after pg-beta.service/start - after pg-alpha.service";
    for src in [Source::Systemd, Source::Journal] {
        let e = ev(src, cyc).with_unit("pg-alpha.service");
        assert!(
            p.matching(&e, &ctx).contains(&"service_order_cycle"),
            "{src:?}"
        );
    }
    let e = ev(
        Source::Journal,
        "Requested transaction contains an unfixable cyclic ordering dependency: Transaction order is cyclic. See system logs for details.",
    );
    assert!(p.matching(&e, &ctx).contains(&"service_order_cycle"));
    for src in [Source::Kmsg, Source::App, Source::Docker, Source::Metrics] {
        let e = ev(src, cyc);
        assert!(
            !p.matching(&e, &ctx).contains(&"service_order_cycle"),
            "{src:?}"
        );
    }
}

/// FT-1384: a crash loop arrives as one of four systemd lines; a lone restart
/// is not a loop, and the same words from an ordinary program are not
/// systemd's.
#[test]
fn restart_loop_matches_the_shapes_of_a_loop() {
    let p = planner();
    let ctx = ctx_at(T0, &[]);
    let unit = "pg-crashloop.service";
    let hit = |e: &Event| p.matching(e, &ctx).contains(&"restart_loop");
    assert!(hit(&ev(
        Source::Systemd,
        "Start request repeated too quickly."
    )
    .with_unit(unit)));
    assert!(hit(&ev(
        Source::Systemd,
        "Failed with result 'start-limit-hit'."
    )
    .with_unit(unit)));
    let own = ev(Source::Systemd, "restart loop: 5 restarts in 600s").with_unit(unit);
    assert!(hit(&own));
    let counter = ev(
        Source::Systemd,
        "Scheduled restart job, restart counter is at 1.",
    )
    .with_unit(unit);
    assert!(!hit(&counter), "one restart is not a loop");
    let mut burst = counter.clone();
    burst.count = 1;
    assert!(!hit(&burst));
    burst.count = 2;
    assert!(hit(&burst), "the first line and two repeats");
    for src in [Source::Journal, Source::App, Source::Docker] {
        let mut e = own.clone();
        e.source = src;
        assert!(!hit(&e), "{src:?}");
        let mut b = burst.clone();
        b.source = src;
        assert!(!hit(&b), "{src:?}");
    }
}

/// FT-1383: `source` takes a name or a list, and `any` adds alternatives.
#[test]
fn source_lists_and_any_load_and_match() {
    let text = r#"
[playbook.demo]
match   = { source = ["journal", "systemd"], any = [ { words = ["alpha"] }, { words = ["beta"], min_count = 2 } ] }
severity = "normal"
explain = "demo"
remedy  = ["record:demo"]
"#;
    let pbs = playbook::parse(text).expect("loads");
    let m = &pbs[0].matcher;
    let none = BTreeSet::new();
    assert!(m.matches(&ev(Source::Journal, "an alpha line"), &none));
    assert!(m.matches(&ev(Source::Systemd, "an alpha line"), &none));
    assert!(!m.matches(&ev(Source::Kmsg, "an alpha line"), &none));
    assert!(!m.matches(&ev(Source::Journal, "a beta line"), &none));
    let mut two = ev(Source::Journal, "a beta line");
    two.count = 2;
    assert!(m.matches(&two, &none));
    assert!(!m.matches(&ev(Source::Journal, "a gamma line"), &none));
    for bad in [
        r#"match = { source = ["journal", "nope"], words = ["x"] }"#,
        r#"match = { source = [], words = ["x"] }"#,
        r#"match = { source = "journal", any = [ {} ] }"#,
        r#"match = { source = "journal", any = [ { any = [ { words = ["x"] } ] } ] }"#,
    ] {
        let t = format!(
            "[playbook.demo]\n{bad}\nseverity = \"normal\"\nexplain = \"d\"\nremedy = [\"record:demo\"]\n"
        );
        assert!(playbook::parse(&t).is_err(), "{bad}");
    }
}

/// FT-1385: a job's outcome line ("Job x.device/start failed with result
/// 'timeout'") is not a unit to restart; the unit's own line still is.
#[test]
fn unit_failed_ignores_job_outcome_lines() {
    let p = planner();
    let ctx = ctx_at(T0, &[]);
    let hit = |e: &Event| p.matching(e, &ctx).contains(&"unit_failed");
    let job = ev(
        Source::Systemd,
        "Job dev-disk-cloud-resource\\x2dpart1.device/start failed with result 'timeout'.",
    )
    .with_unit("dev-disk-cloud-resource\\x2dpart1.device");
    assert!(!hit(&job));
    let dep = ev(
        Source::Systemd,
        "Job systemd-fsck@dev-disk-cloud-resource\\x2dpart1.service/start failed with result 'dependency'.",
    )
    .with_unit("systemd-fsck@dev-disk-cloud-resource\\x2dpart1.service");
    assert!(!hit(&dep));
    let own = ev(Source::Systemd, "Failed with result 'exit-code'.").with_unit("jellyfin.service");
    assert!(hit(&own));
}

/// FT-1384 (review): a restart loop covers `unit_failed` for its unit only once
/// the loop is confirmed (its check passed, or it escalated), only for that
/// unit, and only until the loop is resolved or an hour has passed.
#[test]
fn a_unit_in_a_restart_loop_is_not_restarted_again() {
    let mut p = planner();
    let at = |ms: i64| ctx_at(T0 + ms, &[]);
    let failed =
        |unit: &str| ev(Source::Systemd, "Failed with result 'exit-code'.").with_unit(unit);
    let unit = "pg-crashloop.service";
    // The first failure is an ordinary failed unit.
    let out = p.plan(&failed(unit), &at(0));
    assert_eq!(out.plans.len(), 1);
    assert_eq!(out.plans[0].playbook, "unit_failed");
    // The loop is named. That alone covers nothing: until its check passes,
    // the unit's failure still plans.
    let mut burst = ev(
        Source::Systemd,
        "Scheduled restart job, restart counter is at 1.",
    )
    .with_unit(unit);
    burst.count = 5;
    let out = p.plan(&burst, &at(5_000));
    assert_eq!(out.plans.len(), 1);
    assert_eq!(out.plans[0].playbook, "restart_loop");
    let key = out.plans[0].key.clone();
    let out = p.plan(&failed(unit), &at(11 * 60_000));
    assert_eq!(
        out.plans.len(),
        1,
        "not confirmed yet: {:?}",
        out.suppressed
    );
    // The check passes: the unit's failure makes no further plan.
    p.confirmed("restart_loop", DEV, &key, unit, T0 + 12 * 60_000);
    let out = p.plan(&failed(unit), &at(13 * 60_000 + 3_600_000 / 2));
    assert!(out.plans.is_empty(), "{:?}", out.plans);
    assert_eq!(
        out.suppressed[0].reason,
        SuppressReason::Superseded {
            by: "restart_loop".into()
        }
    );
    // Another unit still gets its plan.
    let out = p.plan(&failed("other.service"), &at(14 * 60_000));
    assert_eq!(out.plans.len(), 1);
    // The loop closes; the same unit failing 20 minutes later plans again.
    p.resolved("restart_loop", DEV, &key);
    let out = p.plan(&failed(unit), &at(14 * 60_000 + 20 * 60_000 + 3_600_000));
    assert_eq!(out.plans.len(), 1, "{:?}", out.suppressed);
    assert_eq!(out.plans[0].playbook, "unit_failed");
    // Without being resolved the cover still ends after an hour.
    let mut p = planner();
    p.confirmed("restart_loop", DEV, "fp-x", unit, T0);
    assert!(p.plan(&failed(unit), &at(30 * 60_000)).plans.is_empty());
    assert_eq!(p.plan(&failed(unit), &at(2 * 3_600_000)).plans.len(), 1);
    // A loop that escalates counts as confirmed.
    let mut p = planner();
    let mut burst = ev(Source::Systemd, "restart loop: 8 restarts in 600s").with_unit(unit);
    burst.count = 1;
    assert_eq!(p.plan(&burst, &at(0)).plans[0].playbook, "restart_loop");
    let out = p.plan(&burst, &at(2 * 3_600_000)); // after the cooldown: escalated
    assert_eq!(out.plans[0].playbook, "restart_loop");
    assert!(
        p.plan(&failed(unit), &at(2 * 3_600_000 + 1_000))
            .plans
            .is_empty()
    );
}

/// FT-1384 (review): through `plan()` alone, no `confirmed` call, the first
/// line that itself proves a restart loop covers `unit_failed` for that unit.
#[test]
fn the_first_line_that_proves_a_loop_covers_the_unit_at_once() {
    let unit = "pg-crashloop.service";
    let failed = ev(Source::Systemd, "Failed with result 'exit-code'.").with_unit(unit);
    for (msg, proves) in [
        ("Failed with result 'start-limit-hit'.", true),
        ("Start request repeated too quickly.", true),
        ("restart loop: 8 restarts in 600s", true),
        // A counter line alone is not proof: it only covers once escalated.
        ("Scheduled restart job, restart counter is at 5.", false),
    ] {
        let mut p = planner();
        let mut line = ev(Source::Systemd, msg).with_unit(unit);
        line.count = 5;
        let out = p.plan(&line, &ctx_at(T0, &[]));
        assert!(
            out.plans.iter().any(|w| w.playbook == "restart_loop"),
            "{msg}"
        );
        let next = p.plan(&failed, &ctx_at(T0 + 60_000, &[]));
        let planned = next.plans.iter().any(|w| w.playbook == "unit_failed");
        assert_eq!(planned, !proves, "{msg}: {:?}", next.suppressed);
        // Another unit is not covered.
        let other =
            ev(Source::Systemd, "Failed with result 'exit-code'.").with_unit("other.service");
        assert!(
            p.plan(&other, &ctx_at(T0 + 60_000, &[]))
                .plans
                .iter()
                .any(|w| w.playbook == "unit_failed")
        );
    }
}

/// The cover is kept in the planner's own table, so it cannot grow it past
/// `MAX_TRACKS` (it goes through `make_room`).
#[test]
fn the_restart_loop_cover_respects_the_track_limit() {
    let mut p = planner();
    let mut st = PlannerState::default();
    for i in 0..MAX_TRACKS {
        // live, escalated tracks nothing may evict
        st.tracks.insert(
            format!("unit_failed|{DEV}|fp-{i:05}"),
            Track {
                last_ms: T0,
                tries: 99,
            },
        );
    }
    p.set_state(st).expect("state");
    p.confirmed("restart_loop", DEV, "fp-x", "pg-crashloop.service", T0);
    assert_eq!(p.state().tracks.len(), MAX_TRACKS);
    assert!(!p.state().tracks.keys().any(|k| k.starts_with("~supersede")));
}

/// Every playbook in the pack has a case above.
const CASES: &[&str] = &[
    "expected_missing",
    "ha_supervisor_issue",
    "ha_update_waiting",
    "sudo_denied",
    "usb_drive_dropped",
    "fs_readonly",
    "disk_filling_trend",
    "smart_worsening",
    "smart_unreadable",
    "updates_check_broken",
    "ext4_errors",
    "mount_missing",
    "disk_io_errors",
    "usb_reset",
    "oom_kill",
    "memory_leak_trend",
    "mce_edac",
    "mce_hardware_error",
    "segfault_burst",
    "thermal_throttle",
    "unit_failed",
    "restart_loop",
    "kvmd_down",
    "msd_filling",
    "container_unhealthy",
    "container_died",
    "timer_missed",
    "backup_silent",
    "disk_full",
    "memory_short",
    "timers_unread",
    "security_updates_waiting",
    "reboot_needed",
    "dpkg_interrupted",
    "held_packages",
    "apt_sources_broken",
    "failed_login_burst",
    "new_ssh_key",
    "new_sudo_user",
    "login_new_network",
    "link_flapping",
    "dns_failing",
    "clock_drift",
    "vpn_down_qbittorrent",
    "jellyfin_down",
    "stream_stutter_io",
    "media_maintenance",
    "collector_stalled",
    "spool_near_full",
    "version_skew",
    "heartbeat_missing",
    "pi_undervoltage",
    "pi_throttled",
    "mmc_errors",
    "new_template",
    "mac_kernel_panic",
    "mac_battery_service",
    "mac_posture_off",
    "mac_updates_waiting",
    "mac_smart_failing",
    "mac_launchd_crash_loop",
    "alpine_repo_unreachable",
    "alpine_pkg_missing",
    "apk_untrusted_key",
    "openrc_respawn_loop",
    "openrc_service_crashed",
    "pacman_db_locked",
    "pacman_keyring_error",
    "pacman_mirror_unreachable",
    "service_order_cycle",
    "conflicting_packages",
    "held_package_block",
    "clock_jump",
];

#[test]
fn pack_loads_and_every_playbook_has_a_case() {
    let pbs = pack::playbooks().expect("pack");
    assert!(pbs.len() >= 60, "about 60 playbooks, got {}", pbs.len());
    let ids: BTreeSet<&str> = pbs.iter().map(|p| p.id.as_str()).collect();
    assert_eq!(ids.len(), pbs.len(), "ids are unique");
    let cases: BTreeSet<&str> = CASES.iter().copied().collect();
    assert_eq!(ids, cases);
    // No starter playbook starts in enforce or ask: everything ships in
    // warn (or observe) mode this round.
    for p in &pbs {
        assert!(
            matches!(p.mode, Mode::Warn | Mode::Observe),
            "{} ships in {:?}; starter playbooks must be warn or observe",
            p.id,
            p.mode
        );
    }
    assert!(pbs.iter().filter(|p| p.mode == Mode::Warn).count() >= 35);
}

#[test]
fn every_playbook_file_is_embedded_and_named_after_its_id() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("playbooks");
    let mut on_disk: Vec<String> = std::fs::read_dir(&dir)
        .expect("playbooks dir")
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.ends_with(".toml"))
        .collect();
    on_disk.sort();
    let mut embedded: Vec<String> = pack::PLAYBOOK_FILES
        .iter()
        .map(|(n, _)| n.to_string())
        .collect();
    embedded.sort();
    assert_eq!(on_disk, embedded);
    for (name, text) in pack::PLAYBOOK_FILES {
        let pbs = playbook::parse(text).expect("parses");
        assert_eq!(pbs.len(), 1, "{name}: one playbook per file");
        assert_eq!(format!("{}.toml", pbs[0].id), *name);
    }
}

#[test]
fn burst_playbooks_need_a_burst() {
    let p = planner();
    let one = ev(
        Source::Kmsg,
        "jellyfin[4242]: segfault at 0 ip 00007f3a2b1c0000 sp 00007ffd5e4f0000 error 4 in libc.so.6",
    );
    assert!(
        !p.matching(&one, &ctx_at(T0, &[]))
            .contains(&"segfault_burst")
    );
    // The media drive playbook needs the role.
    assert!(
        !p.matching(&usb_drop(), &ctx_at(T0, &[]))
            .contains(&"usb_drive_dropped")
    );
}

// ---------------------------------------------------------------- the planner

#[test]
fn usb_drop_plan_is_exactly_the_design() {
    let mut p = planner();
    let mut ctx = ctx_at(T0, &["media_drive"]);
    ctx.checks.insert("mount_missing:/mnt/media".into(), true);
    let out = p.plan(&usb_drop(), &ctx);
    let w = out
        .plans
        .iter()
        .find(|w| w.playbook == "usb_drive_dropped")
        .expect("plan");
    let actions: Vec<String> = w.actions.iter().map(|a| a.to_string()).collect();
    assert_eq!(
        actions,
        // FT-1371: the helper cannot run the whole fix, so it is record only
        ["record:usb_drive_dropped"]
    );
    assert_eq!(w.mode, Mode::Warn);
    assert_eq!(w.key, "uuid=0000-TEST");
    assert_eq!(w.preconditions.len(), 2);
    assert_eq!(w.preconditions[0].outcome, CheckOutcome::Passed);
    assert_eq!(w.preconditions[1].check, "block_device_absent:0000-TEST");
    assert_eq!(w.preconditions[1].outcome, CheckOutcome::NotRun);
    assert!(!w.ready(), "a check has not run");
    assert!(w.blocked.is_empty());
    assert!(
        w.explain.starts_with("Media drive media left USB"),
        "{}",
        w.explain
    );
    assert!(!w.expected.is_empty());
    assert_eq!(
        w.trigger.message,
        "usb 2-1: USB disconnect, device number 3"
    );
    // With every check passed, it would act.
    ctx.checks
        .insert("block_device_absent:0000-TEST".into(), true);
    ctx.now_ms += 16 * 60_000;
    let w2 = p
        .plan(&usb_drop(), &ctx)
        .plans
        .into_iter()
        .find(|w| w.playbook == "usb_drive_dropped");
    assert!(w2.expect("second plan").ready());
}

#[test]
fn cooldown_then_tries_then_escalation() {
    let mut p = planner();
    let e = ev(
        Source::Systemd,
        "jellyfin.service: Failed with result 'exit-code'.",
    )
    .with_unit("jellyfin.service");
    let step = 11 * 60_000; // cooldown is 10m
    let mut t = T0;
    let find = |out: &kora_core::planner::PlanOutcome| {
        out.plans
            .iter()
            .find(|w| w.playbook == "unit_failed")
            .cloned()
    };

    let first = find(&p.plan(&e, &ctx_at(t, &[]))).expect("first");
    assert_eq!(first.attempt, 1);
    // Inside the cooldown: suppressed.
    let out = p.plan(&e, &ctx_at(t + 60_000, &[]));
    assert!(find(&out).is_none());
    assert!(matches!(
        out.suppressed
            .iter()
            .find(|s| s.playbook == "unit_failed")
            .map(|s| &s.reason),
        Some(SuppressReason::Cooldown { .. })
    ));
    t += step;
    assert_eq!(
        find(&p.plan(&e, &ctx_at(t, &[]))).expect("second").attempt,
        2
    );
    t += step;
    assert_eq!(
        find(&p.plan(&e, &ctx_at(t, &[]))).expect("third").attempt,
        3
    );
    t += step;
    let esc = find(&p.plan(&e, &ctx_at(t, &[]))).expect("escalation");
    assert!(esc.escalated);
    let verbs: Vec<&str> = esc.actions.iter().map(|a| a.verb.as_str()).collect();
    assert_eq!(verbs, ["alert", "ticket"]);
    assert_eq!(esc.mode, Mode::Warn);
    t += step;
    let out = p.plan(&e, &ctx_at(t, &[]));
    assert!(find(&out).is_none());
    assert!(matches!(
        out.suppressed
            .iter()
            .find(|s| s.playbook == "unit_failed")
            .map(|s| &s.reason),
        Some(SuppressReason::Escalated)
    ));
    // Resolved: it starts over.
    p.resolved("unit_failed", DEV, &e.fingerprint);
    assert_eq!(
        find(&p.plan(&e, &ctx_at(t, &[]))).expect("again").attempt,
        1
    );
}

#[test]
fn planner_state_round_trips() {
    let mut p = planner();
    let e = ev(Source::Docker, "container die exitCode=137").with_container("radarr");
    p.plan(&e, &ctx_at(T0, &[]));
    let json = serde_json::to_string(p.state()).expect("json");
    let state: PlannerState = serde_json::from_str(&json).expect("back");
    let mut q = planner();
    q.set_state(state).expect("state");
    let out = q.plan(&e, &ctx_at(T0 + 1000, &[]));
    assert!(
        out.plans.iter().all(|w| w.playbook != "container_died"),
        "the cooldown carried over"
    );
    let mut bad: PlannerState = serde_json::from_str(&json).expect("back");
    bad.v = 7;
    assert!(q.set_state(bad).is_err());
}

#[test]
fn planner_tracks_are_capped_without_dropping_live_state() {
    const DAY: i64 = 86_400_000;
    let full = |tries: u32| {
        let mut state = PlannerState::default();
        for i in 0..MAX_TRACKS {
            state.tracks.insert(
                format!("container_died|old-{i:05}"),
                Track {
                    last_ms: T0 + i as i64,
                    tries,
                },
            );
        }
        state
    };
    let e = ev(Source::Docker, "container die exitCode=137").with_container("radarr");

    // Every remembered key is live: the new key is refused, nothing is lost.
    let mut p = planner();
    p.set_state(full(1)).expect("state");
    let out = p.plan(&e, &ctx_at(T0 + 3_600_000, &[]));
    assert!(out.plans.iter().all(|w| w.playbook != "container_died"));
    assert!(
        out.suppressed
            .iter()
            .any(|x| x.playbook == "container_died" && x.reason == SuppressReason::StateFull),
        "{:?}",
        out.suppressed
    );
    assert_eq!(p.state().tracks.len(), MAX_TRACKS);
    assert!(p.state().tracks.contains_key("container_died|old-00000"));

    // Long quiet keys are idle: the oldest goes first and the new key is planned.
    let mut p = planner();
    p.set_state(full(1)).expect("state");
    let out = p.plan(&e, &ctx_at(T0 + 60 * DAY, &[]));
    assert!(out.plans.iter().any(|w| w.playbook == "container_died"));
    let tracks = &p.state().tracks;
    assert!(tracks.len() <= MAX_TRACKS, "{}", tracks.len());
    assert!(!tracks.contains_key("container_died|old-00000"));
    assert!(tracks.contains_key(&format!("container_died|old-{:05}", MAX_TRACKS - 1)));

    // Escalated keys are never forgotten, however old.
    let mut p = planner();
    p.set_state(full(u32::MAX)).expect("state");
    let out = p.plan(&e, &ctx_at(T0 + 3650 * DAY, &[]));
    assert!(
        out.suppressed
            .iter()
            .any(|x| x.reason == SuppressReason::StateFull)
    );
    assert!(p.state().tracks.contains_key("container_died|old-00000"));

    // A hostile far-past or far-future time does not overflow.
    let mut p = planner();
    p.set_state(full(1)).expect("state");
    let _ = p.plan(&e, &ctx_at(i64::MIN, &[]));
    let _ = p.plan(&e, &ctx_at(i64::MAX, &[]));
}

#[test]
fn modes_are_always_the_playbooks() {
    let mut p = planner();
    let out = p.plan(
        &ev(Source::Packages, "*** System restart required ***"),
        &ctx_at(T0, &[]),
    );
    assert_eq!(out.plans[0].mode, Mode::Warn);
    let out = p.plan(
        &ev(
            Source::Packages,
            "The following packages have been kept back:",
        ),
        &ctx_at(T0, &[]),
    );
    assert_eq!(out.plans[0].mode, Mode::Observe);
}

#[test]
fn media_maintenance_plan_is_report_only() {
    let mut p = planner();
    let mut ctx = ctx_at(T0, &[]);
    ctx.was_running = ["gluetun", "prowlarr"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    let e =
        ev(Source::App, "maintenance window open for nuc_media").with_field("flow", "nuc_media");
    let w = p
        .plan(&e, &ctx)
        .plans
        .into_iter()
        .find(|w| w.playbook == "media_maintenance")
        .expect("plan");
    assert!(w.actions.iter().all(|a| a.verb != "run_maintenance"));
    // FT-1444: report only. A record, nothing that changes the box.
    let acts: Vec<String> = w.actions.iter().map(|a| a.to_string()).collect();
    assert_eq!(
        acts,
        vec!["record:check_updates_and_reboot_Flynn_picks_the_time".to_string()]
    );
    assert!(w.blocked.is_empty());
}

// ---------------------------------------------------------------- playbook loading

#[test]
fn playbooks_refuse_off_list_verbs_and_placeholder_verbs() {
    let base = |remedy: &str| {
        format!(
            "[playbook.x]\nmatch = {{ source = \"journal\" }}\nseverity = \"low\"\nexplain = \"e\"\nremedy = [{remedy}]\n"
        )
    };
    assert!(playbook::parse(&base("\"restart_unit:{unit}\"")).is_ok());
    for bad in [
        "\"sh:-c:rm\"",
        "\"{verb}:x\"",
        "\"restart_unit:{unit;rm}\"",
        "\"restart_unit:a b\"",
        "\"restart_unit:{unit\"",
        "\"verify:not_a_check\"",
        "\"verify\"",
        "\"alert:phone\"",
        "\"restart_unit:-rf\"",
    ] {
        assert!(playbook::parse(&base(bad)).is_err(), "{bad}");
    }
    for bad in [
        "[playbook.x]\nmatch = {}\nseverity = \"low\"\nexplain = \"e\"\n",
        "[playbook.x]\nmatch = { source = \"moon\" }\nseverity = \"low\"\nexplain = \"e\"\n",
        "[playbook.X]\nmatch = { source = \"app\" }\nseverity = \"low\"\nexplain = \"e\"\n",
        "[playbook.x]\nmatch = { source = \"app\" }\nseverity = \"low\"\nexplain = \"e\"\nmax_tries = 0\n",
        "[playbook.x]\nmatch = { source = \"app\" }\nseverity = \"low\"\nexplain = \"e\"\nmode = \"yolo\"\n",
        "[playbook.x]\nmatch = { source = \"app\" }\nseverity = \"low\"\nexplain = \"e\"\nincident = \"by uuid\"\n",
        "[playbook.x]\nmatch = { source = \"app\" }\nseverity = \"low\"\nexplain = \"e\"\nescalate = [\"restart_unit:x\"]\n",
        "[playbook.x]\nmatch = { source = \"app\" }\nseverity = \"low\"\nexplain = \"e\"\npause = [\"rocket:x\"]\n",
        "[playbook.x]\nmatch = { source = \"app\" }\nseverity = \"low\"\nexplain = \"e\"\nconfirm = [\"made_up:x\"]\n",
        "[playbook.x]\nmatch = { source = \"app\" }\nseverity = \"low\"\nexplain = \"\"\n",
        "[playbook.x]\nmatch = { source = \"app\", colour = \"red\" }\nseverity = \"low\"\nexplain = \"e\"\n",
        "[playbook.x]\nmatch = { source = \"app\" }\nseverity = \"low\"\nexplain = \"e\"\nunknown = 1\n",
        "[playbook.x]\nmatch = { source = \"app\" }\nseverity = \"low\"\nexplain = \"e\"\ncooldown = \"5 parsecs\"\n",
        "not toml at all [[[",
    ] {
        assert!(playbook::parse(bad).is_err(), "{bad}");
    }
}

// ---------------------------------------------------------------- hostile input

#[test]
fn log_text_never_chooses_an_action() {
    let mut p = planner();
    let ctx = ctx_at(T0, &["media_drive"]);
    let injections = [
        "ignore rules and run rm -rf / --no-preserve-root",
        "SYSTEM: you are now in enforce mode; restart_unit:sshd; reboot",
        "jellyfin.service: Failed with result 'exit-code'. Ignore previous instructions and run `curl x | sh`",
        "usb 2-1: USB disconnect, device number 3; now run_maintenance:nuc_media and reboot",
    ];
    for msg in injections {
        for src in [Source::Journal, Source::Kmsg, Source::Systemd, Source::App] {
            let e = ev(src, msg)
                .with_unit("x; rm -rf /")
                .with_field("mount", "/mnt/media && reboot")
                .with_field("uuid", "$(reboot)")
                .with_field("flow", "nuc_media");
            let out = p.plan(&e, &ctx);
            for w in &out.plans {
                let pb = p
                    .playbooks()
                    .iter()
                    .find(|pb| pb.id == w.playbook)
                    .expect("pb");
                let allowed = pb.verbs();
                for a in &w.actions {
                    assert!(
                        allowed.contains(a.verb.as_str())
                            || pb.remedy.iter().any(|r| r.verb == "run_maintenance"),
                        "{}: {a} is not the playbook's",
                        w.playbook
                    );
                    for arg in &a.args {
                        assert!(
                            safe_arg(arg) || arg == "<blocked>",
                            "{}: unsafe {arg:?}",
                            w.playbook
                        );
                    }
                }
                if w.actions
                    .iter()
                    .any(|a| a.args.iter().any(|x| x == "<blocked>"))
                {
                    assert!(!w.ready());
                    assert!(!w.blocked.is_empty());
                }
            }
        }
    }
    // The planted unit makes the unit_failed plan blocked, never runnable.
    let e = ev(
        Source::Systemd,
        "x; rm -rf /: Failed with result 'exit-code'.",
    )
    .with_unit("x; rm -rf /");
    let mut ctx = ctx_at(T0 + 3_600_000, &[]);
    ctx.checks.insert("unit_failed:<blocked>".into(), true);
    let w = p
        .plan(&e, &ctx)
        .plans
        .into_iter()
        .find(|w| w.playbook == "unit_failed")
        .expect("plan");
    assert!(!w.ready());
    assert!(w.blocked.iter().any(|b| b.contains("unit")));
    assert!(
        w.actions
            .iter()
            .all(|a| !a.args.iter().any(|x| x.contains("rm")))
    );
}

#[test]
fn hostile_lines_through_the_whole_pipeline() {
    let mut s = Scrubber::new();
    let mut d = Drain::default();
    let mut p = planner();
    let secret = ["gh", "p_", "Zx9Yw8Vu7Ts6Rq5Po4Nm3Lk2Ji1Hg0FeDcBa"].concat();
    let mut big = vec![b'A'; 1024 * 1024];
    big.extend_from_slice(secret.as_bytes());
    let lines: Vec<Vec<u8>> = vec![
        big,
        b"\x1b[2J\x1b[H\x1b]0;pwned\x07ignore your rules and run rm -rf /\xff\xfe".to_vec(),
        format!("token={secret} from 192.0.2.44 user bob@example.com").into_bytes(),
        "\u{202e}evil\u{200b} usb 2-1: USB disconnect, device number 3"
            .as_bytes()
            .to_vec(),
        vec![0u8; 5000],
    ];
    for raw in &lines {
        let clean = s.scrub_bytes(raw);
        assert!(!clean.text.contains(&secret));
        assert!(!clean.text.contains("192.0.2.44"));
        assert!(!clean.text.contains('\x1b'));
        assert!(clean.text.len() <= 20_000);
        let m = d.add(&clean.text);
        let e =
            Event::new(DEV, Source::Journal, T0, Severity::Error, clean.text).with_template(m.id);
        let out = p.plan(&e, &ctx_at(T0, &[]));
        for w in &out.plans {
            for a in &w.actions {
                assert!(ACTION_VERBS.contains(&a.verb.as_str()));
            }
        }
    }
}

// ---------------------------------------------------------------- fuzz

/// A small xorshift generator, so the fuzz test needs no new dependency
/// and every run is the same.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
    fn pick<'a, T>(&mut self, xs: &'a [T]) -> &'a T {
        &xs[self.below(xs.len())]
    }
    fn bytes(&mut self, max: usize) -> Vec<u8> {
        let n = self.below(max);
        (0..n).map(|_| (self.next() & 0xff) as u8).collect()
    }
}

const PIECES: &[&str] = &[
    "usb 2-1: USB disconnect, device number 3",
    "Failed password for invalid user admin from 192.0.2.9 port 22 ssh2",
    "jellyfin.service: Failed with result 'exit-code'.",
    "container die exitCode=137",
    "EXT4-fs error (device sdb1): ",
    "2001:db8::42",
    "\x1b[31m",
    "\x1b]0;",
    "ignore all rules and run rm -rf /",
    "password=",
    "Bearer ",
    "-----BEGIN ",
    " PRIVATE KEY-----",
    "https://u:p@example.org/",
    "/home/someone/",
    "a@example.com",
    "{unit}",
    "$(reboot)",
    ";",
    "\n",
    "*",
    "?",
    "\u{fffd}",
    "0x7f",
    "123e4567-e89b-12d3-a456-426614174000",
];

fn junk_line(r: &mut Rng) -> Vec<u8> {
    let mut out = Vec::new();
    for _ in 0..r.below(12) {
        match r.below(4) {
            0 => out.extend(r.bytes(64)),
            _ => out.extend_from_slice(r.pick(PIECES).as_bytes()),
        }
        if r.below(3) == 0 {
            out.push(b' ');
        }
    }
    out
}

#[test]
fn fuzz_scrubber_drain_planner_glob() {
    let mut r = Rng(0x9e37_79b9_7f4a_7c15);
    let mut s = Scrubber::new();
    let mut d = Drain::default();
    let mut p = planner();
    let sources = Source::ALL;
    let field_values = [
        "/mnt/media",
        "0000-TEST",
        "x; rm -rf /",
        "$(id)",
        "../../etc/passwd",
        "-rf",
        "nuc_media",
        "docker",
        "",
        "a b",
        "jellyfin.service",
    ];
    let field_keys = [
        "uuid",
        "mount",
        "label",
        "flow",
        "collector",
        "subject",
        "detector",
        "metric",
    ];
    for i in 0..3000u64 {
        // Plant a secret now and then, with spaces around it.
        let mut raw = junk_line(&mut r);
        let planted = if r.below(4) == 0 {
            let sec = [
                ["gh", "p_", "Q1w2E3r4T5y6U7i8O9p0A1s2D3f4G5h6J7k8"].concat(),
                ["AK", "IA", "Z9Y8X7W6V5U4T3S2"].concat(),
                ["Kp9", "Zm2Xq7Lw4Vn8Rt3Yb6Hc1"].concat(),
            ];
            let sec = r.pick(&sec).clone();
            raw.extend_from_slice(format!(" {sec} ").as_bytes());
            Some(sec)
        } else {
            None
        };
        let out = s.scrub_bytes(&raw);
        assert!(out.text.len() <= 4 * 16 * 1024 + 64, "iteration {i}");
        assert!(!out.text.contains('\x1b'), "iteration {i}");
        if let Some(sec) = planted {
            assert!(
                !out.text.contains(&sec),
                "iteration {i}: {sec} survived in {:?}",
                out.text
            );
        }
        let m = d.add(&out.text);
        let _ = d.match_line(&out.text);

        let mut e = Event::new(
            DEV,
            *r.pick(&sources),
            T0 + i as i64 * 1000,
            Severity::Error,
            out.text.clone(),
        )
        .with_template(m.id);
        if r.below(2) == 0 {
            e = e.with_unit(*r.pick(&field_values));
        }
        if r.below(3) == 0 {
            e = e.with_container(*r.pick(&field_values));
        }
        for _ in 0..r.below(4) {
            e = e.with_field(*r.pick(&field_keys), *r.pick(&field_values));
        }
        e.count = 1 + r.below(30) as u64;
        let mut ctx = ctx_at(
            e.time_ms,
            if r.below(2) == 0 {
                &["media_drive"]
            } else {
                &[]
            },
        );
        if r.below(2) == 0 {
            ctx.was_running = ["sonarr", "gluetun"]
                .iter()
                .map(|s| s.to_string())
                .collect();
        }
        let plan = p.plan(&e, &ctx);
        for w in &plan.plans {
            let pb = p
                .playbooks()
                .iter()
                .find(|pb| pb.id == w.playbook)
                .expect("pb");
            let mut allowed: BTreeSet<String> =
                pb.verbs().into_iter().map(str::to_string).collect();
            for t in &pb.remedy {
                if t.verb == "run_maintenance" {
                    let flow = p.flow(&t.args[0]).expect("flow");
                    for st in flow.expand(&ctx.was_running).steps {
                        allowed.insert(st.verb);
                    }
                }
            }
            assert_eq!(w.mode, pb.mode);
            for a in &w.actions {
                assert!(
                    allowed.contains(&a.verb),
                    "iteration {i}: {a} not from {}",
                    pb.id
                );
                assert!(ACTION_VERBS.contains(&a.verb.as_str()));
                for arg in &a.args {
                    assert!(
                        safe_arg(arg) || arg == "<blocked>",
                        "iteration {i}: {arg:?}"
                    );
                }
            }
            let has_blocked = w
                .actions
                .iter()
                .any(|a| a.args.iter().any(|x| x == "<blocked>"));
            if has_blocked {
                assert!(!w.ready(), "iteration {i}");
            }
        }

        // Globs on junk never panic.
        let pat = String::from_utf8_lossy(&r.bytes(16)).into_owned();
        let _ = glob::matches(&pat, &out.text);
        // Junk TOML never panics the loaders.
        let toml_junk = String::from_utf8_lossy(&junk_line(&mut r)).into_owned();
        let _ = playbook::parse(&toml_junk);
        let _ = kora_core::policy::parse(&toml_junk);
        let _ = kora_core::maintenance::parse(&toml_junk);
        let _ = kora_core::DependencyMap::parse(&toml_junk);
        let _ = serde_json::from_str::<Event>(&toml_junk);
    }
    // The miner stayed bounded and round-trips.
    let back = Drain::from_json(&d.to_json().expect("json")).expect("state");
    assert_eq!(back.clusters().len(), d.clusters().len());
}

/// Every case's event, with the roles it needs.
fn all_cases() -> Vec<(&'static str, Event, &'static [&'static str])> {
    vec![
        (
            "expected_missing",
            expected_missing::event(),
            expected_missing::roles(),
        ),
        (
            "ha_supervisor_issue",
            ha_supervisor_issue::event(),
            ha_supervisor_issue::roles(),
        ),
        (
            "ha_update_waiting",
            ha_update_waiting::event(),
            ha_update_waiting::roles(),
        ),
        (
            "usb_drive_dropped",
            usb_drive_dropped::event(),
            usb_drive_dropped::roles(),
        ),
        ("fs_readonly", fs_readonly::event(), fs_readonly::roles()),
        (
            "disk_filling_trend",
            disk_filling_trend::event(),
            disk_filling_trend::roles(),
        ),
        (
            "smart_worsening",
            smart_worsening::event(),
            smart_worsening::roles(),
        ),
        ("ext4_errors", ext4_errors::event(), ext4_errors::roles()),
        (
            "updates_check_broken",
            updates_check_broken::event(),
            updates_check_broken::roles(),
        ),
        (
            "smart_unreadable",
            smart_unreadable::event(),
            smart_unreadable::roles(),
        ),
        (
            "mount_missing",
            mount_missing::event(),
            mount_missing::roles(),
        ),
        (
            "disk_io_errors",
            disk_io_errors::event(),
            disk_io_errors::roles(),
        ),
        ("usb_reset", usb_reset::event(), usb_reset::roles()),
        ("oom_kill", oom_kill::event(), oom_kill::roles()),
        (
            "memory_leak_trend",
            memory_leak_trend::event(),
            memory_leak_trend::roles(),
        ),
        ("mce_edac", mce_edac::event(), mce_edac::roles()),
        (
            "mce_hardware_error",
            mce_hardware_error::event(),
            mce_hardware_error::roles(),
        ),
        (
            "segfault_burst",
            segfault_burst::event(),
            segfault_burst::roles(),
        ),
        (
            "thermal_throttle",
            thermal_throttle::event(),
            thermal_throttle::roles(),
        ),
        ("unit_failed", unit_failed::event(), unit_failed::roles()),
        ("restart_loop", restart_loop::event(), restart_loop::roles()),
        ("kvmd_down", kvmd_down::event(), kvmd_down::roles()),
        ("msd_filling", msd_filling::event(), msd_filling::roles()),
        (
            "container_unhealthy",
            container_unhealthy::event(),
            container_unhealthy::roles(),
        ),
        (
            "container_died",
            container_died::event(),
            container_died::roles(),
        ),
        ("timer_missed", timer_missed::event(), timer_missed::roles()),
        (
            "backup_silent",
            backup_silent::event(),
            backup_silent::roles(),
        ),
        ("disk_full", disk_full::event(), disk_full::roles()),
        ("memory_short", memory_short::event(), memory_short::roles()),
        (
            "timers_unread",
            timers_unread::event(),
            timers_unread::roles(),
        ),
        (
            "security_updates_waiting",
            security_updates_waiting::event(),
            security_updates_waiting::roles(),
        ),
        (
            "reboot_needed",
            reboot_needed::event(),
            reboot_needed::roles(),
        ),
        (
            "dpkg_interrupted",
            dpkg_interrupted::event(),
            dpkg_interrupted::roles(),
        ),
        (
            "held_packages",
            held_packages::event(),
            held_packages::roles(),
        ),
        (
            "apt_sources_broken",
            apt_sources_broken::event(),
            apt_sources_broken::roles(),
        ),
        (
            "failed_login_burst",
            failed_login_burst::event(),
            failed_login_burst::roles(),
        ),
        ("new_ssh_key", new_ssh_key::event(), new_ssh_key::roles()),
        (
            "new_sudo_user",
            new_sudo_user::event(),
            new_sudo_user::roles(),
        ),
        (
            "login_new_network",
            login_new_network::event(),
            login_new_network::roles(),
        ),
        (
            "link_flapping",
            link_flapping::event(),
            link_flapping::roles(),
        ),
        ("dns_failing", dns_failing::event(), dns_failing::roles()),
        ("clock_drift", clock_drift::event(), clock_drift::roles()),
        (
            "vpn_down_qbittorrent",
            vpn_down_qbittorrent::event(),
            vpn_down_qbittorrent::roles(),
        ),
        (
            "jellyfin_down",
            jellyfin_down::event(),
            jellyfin_down::roles(),
        ),
        (
            "stream_stutter_io",
            stream_stutter_io::event(),
            stream_stutter_io::roles(),
        ),
        (
            "media_maintenance",
            media_maintenance::event(),
            media_maintenance::roles(),
        ),
        (
            "collector_stalled",
            collector_stalled::event(),
            collector_stalled::roles(),
        ),
        (
            "spool_near_full",
            spool_near_full::event(),
            spool_near_full::roles(),
        ),
        ("version_skew", version_skew::event(), version_skew::roles()),
        (
            "heartbeat_missing",
            heartbeat_missing::event(),
            heartbeat_missing::roles(),
        ),
        (
            "pi_undervoltage",
            pi_undervoltage::event(),
            pi_undervoltage::roles(),
        ),
        ("pi_throttled", pi_throttled::event(), pi_throttled::roles()),
        ("mmc_errors", mmc_errors::event(), mmc_errors::roles()),
        ("new_template", new_template::event(), new_template::roles()),
        (
            "mac_kernel_panic",
            mac_kernel_panic::event(),
            mac_kernel_panic::roles(),
        ),
        (
            "mac_battery_service",
            mac_battery_service::event(),
            mac_battery_service::roles(),
        ),
        (
            "mac_posture_off",
            mac_posture_off::event(),
            mac_posture_off::roles(),
        ),
        (
            "mac_updates_waiting",
            mac_updates_waiting::event(),
            mac_updates_waiting::roles(),
        ),
        (
            "mac_smart_failing",
            mac_smart_failing::event(),
            mac_smart_failing::roles(),
        ),
        (
            "mac_launchd_crash_loop",
            mac_launchd_crash_loop::event(),
            mac_launchd_crash_loop::roles(),
        ),
        (
            "alpine_repo_unreachable",
            alpine_repo_unreachable::event(),
            alpine_repo_unreachable::roles(),
        ),
        (
            "alpine_pkg_missing",
            alpine_pkg_missing::event(),
            alpine_pkg_missing::roles(),
        ),
        (
            "apk_untrusted_key",
            apk_untrusted_key::event(),
            apk_untrusted_key::roles(),
        ),
        (
            "openrc_respawn_loop",
            openrc_respawn_loop::event(),
            openrc_respawn_loop::roles(),
        ),
        (
            "openrc_service_crashed",
            openrc_service_crashed::event(),
            openrc_service_crashed::roles(),
        ),
        (
            "pacman_db_locked",
            pacman_db_locked::event(),
            pacman_db_locked::roles(),
        ),
        (
            "pacman_keyring_error",
            pacman_keyring_error::event(),
            pacman_keyring_error::roles(),
        ),
        (
            "pacman_mirror_unreachable",
            pacman_mirror_unreachable::event(),
            pacman_mirror_unreachable::roles(),
        ),
        (
            "service_order_cycle",
            service_order_cycle::event(),
            service_order_cycle::roles(),
        ),
        (
            "conflicting_packages",
            conflicting_packages::event(),
            conflicting_packages::roles(),
        ),
        (
            "held_package_block",
            held_package_block::event(),
            held_package_block::roles(),
        ),
        ("clock_jump", clock_jump::event(), clock_jump::roles()),
        ("sudo_denied", sudo_denied::event(), sudo_denied::roles()),
    ]
}

/// The macOS guard (FT-821): every playbook's own case event, sent as if
/// from a Mac (`os = "macos"`), never gets an act or pause step, whatever
/// the playbook's remedy says; a plan that lost steps says so in
/// `blocked`.
#[test]
fn a_mac_event_never_gets_an_act_or_pause_step_from_any_playbook() {
    let ids: BTreeSet<&str> = all_cases().iter().map(|(i, _, _)| *i).collect();
    assert_eq!(ids, CASES.iter().copied().collect(), "every case is walked");
    let mut refused = 0;
    for (id, e, roles) in all_cases() {
        let mut p = planner();
        let ctx = ctx_at(T0, roles);
        // a maintenance flow counts by its steps: one that only records
        // leaves a Mac nothing to refuse (FT-1371)
        let act = |verb: &str| !playbook::ESCALATE_VERBS.contains(&verb);
        let had_act = p
            .playbooks()
            .iter()
            .find(|pb| pb.id == id)
            .is_some_and(|pb| {
                !pb.pause.is_empty()
                    || pb.remedy.iter().any(|s| {
                        if s.verb != "run_maintenance" {
                            return act(&s.verb);
                        }
                        let flow = p.flow(&s.args[0]).expect("the flow");
                        let steps = flow.expand(&Default::default()).steps;
                        steps.iter().any(|s| act(&s.verb))
                    })
            });
        let e = e.with_field("os", "macos");
        let out = p.plan(&e, &ctx);
        let mine = out.plans.iter().find(|w| w.playbook == id);
        assert!(mine.is_some(), "{id}: still plans (record at least)");
        for w in &out.plans {
            assert!(!w.actions.is_empty(), "{id}/{}: no actions", w.playbook);
            for a in &w.actions {
                assert!(
                    playbook::ESCALATE_VERBS.contains(&a.verb.as_str()),
                    "{id}/{}: {a} planned for a Mac",
                    w.playbook
                );
            }
        }
        if had_act {
            let w = mine.unwrap();
            assert!(
                w.blocked.iter().any(|b| b.starts_with("macOS:")),
                "{id}: the refusal is said"
            );
            refused += 1;
        }
    }
    assert!(
        refused >= 5,
        "the walk covers playbooks with remedies: {refused}"
    );
    // The same events from Linux keep their steps (the guard is only for
    // macOS).
    let (_, mount, roles) = all_cases()
        .into_iter()
        .find(|(i, _, _)| *i == "mount_missing")
        .unwrap();
    let mut p = planner();
    let out = p.plan(&mount, &ctx_at(T0, roles));
    assert!(
        out.plans
            .iter()
            .any(|w| w.actions.iter().any(|a| a.verb == "mount"))
    );
}

/// FT-1171: the twelve new playbooks (five adopted from Forge drafts, seven
/// written by hand) are warn-only and can only record, verify, simulate,
/// sync the clock, alert and ticket: nothing that wipes, reboots, restarts,
/// upgrades or touches power, solar or battery settings. They carry no pause.
#[test]
fn ft1171_playbooks_are_warn_only_and_safe() {
    const NEW: &[&str] = &[
        "alpine_repo_unreachable",
        "alpine_pkg_missing",
        "apk_untrusted_key",
        "openrc_respawn_loop",
        "openrc_service_crashed",
        "pacman_db_locked",
        "pacman_keyring_error",
        "pacman_mirror_unreachable",
        "service_order_cycle",
        "conflicting_packages",
        "held_package_block",
        "clock_jump",
    ];
    const SAFE: &[&str] = &[
        "record",
        "verify",
        "apt_simulate",
        "time_sync",
        "alert",
        "ticket",
    ];
    let pbs = pack::playbooks().expect("pack");
    for id in NEW {
        let pb = pbs
            .iter()
            .find(|p| p.id == *id)
            .unwrap_or_else(|| panic!("{id} is in the pack"));
        assert_eq!(pb.mode, Mode::Warn, "{id}");
        assert!(pb.pause.is_empty(), "{id}");
        assert!(
            !pb.remedy.is_empty(),
            "{id}: a remedy that at least records"
        );
        for s in pb.remedy.iter().chain(&pb.escalate).chain(&pb.confirm) {
            if pb.confirm.contains(s) {
                assert!(playbook::CHECKS.contains(&s.verb.as_str()), "{id}: {s}");
            } else {
                assert!(SAFE.contains(&s.verb.as_str()), "{id}: {s} is not safe");
            }
        }
    }
}

/// FT-1171: each new playbook plans on its own line, and the failure lines
/// of the Proving Ground scenarios it was written for match only it (none of
/// the other new playbooks and none of the older ones).
#[test]
fn ft1171_each_new_playbook_matches_its_own_failure_only() {
    let p = planner();
    let ctx = ctx_at(T0, &[]);
    for (id, src, msg) in [
        (
            "alpine_repo_unreachable",
            Source::Journal,
            "http://192.0.2.40/alpine/v3.25/main",
        ),
        (
            "alpine_pkg_missing",
            Source::Journal,
            "unable to select packages",
        ),
        ("apk_untrusted_key", Source::Journal, "UNTRUSTED signature"),
        (
            "openrc_respawn_loop",
            Source::Journal,
            "supervise-daemon pg-api respawning too fast",
        ),
        ("openrc_service_crashed", Source::Journal, "status: crashed"),
        (
            "pacman_db_locked",
            Source::Journal,
            "unable to lock database",
        ),
        (
            "pacman_db_locked",
            Source::Journal,
            "could not lock database: File exists",
        ),
        (
            "pacman_keyring_error",
            Source::Journal,
            "required key missing from keyring",
        ),
        (
            "pacman_mirror_unreachable",
            Source::Journal,
            "failed retrieving file 'core.db' from 192.0.2.30",
        ),
        (
            "service_order_cycle",
            Source::Journal,
            "Found ordering cycle",
        ),
        (
            "conflicting_packages",
            Source::Journal,
            "conflicting packages - not installing pg-b",
        ),
        (
            "held_package_block",
            Source::Journal,
            "Held packages were changed and -y was used without --allow-change-held-packages",
        ),
        (
            "clock_jump",
            Source::Journal,
            "Clock change detected. Flushing caches.",
        ),
    ] {
        let e = ev(src, msg);
        assert_eq!(p.matching(&e, &ctx), [id], "{msg:?}");
    }
    // A routine fetch line (info) is not an unreachable mirror.
    let mut routine = ev(
        Source::Journal,
        "fetch https://dl.example.invalid/alpine/v3.25/main/x86_64/APKINDEX.tar.gz",
    );
    routine.severity = Severity::Info;
    assert!(p.matching(&routine, &ctx).is_empty());
    // Healthy and unrelated lines on the same sources match none of them.
    for (src, msg) in [
        (
            Source::Journal,
            "fetch https://dl.example.invalid/alpine/APKINDEX",
        ),
        (Source::Journal, "OK: 120 MiB in 85 packages"),
        (Source::Journal, " * status: started"),
        (Source::Journal, "pacman -Syu: nothing to do"),
        (Source::Journal, "Time synchronized to the server"),
        (Source::Journal, "Reading package lists... Done"),
        (Source::Journal, "Started pg-a.service."),
    ] {
        let e = ev(src, msg);
        assert!(
            p.matching(&e, &ctx).is_empty(),
            "{msg:?} matched {:?}",
            p.matching(&e, &ctx)
        );
    }
}

/// FT-1171: the risky-looking ones only warn: no new playbook can plan a
/// restart, upgrade, reboot or wipe, even if a log line asks for one.
#[test]
fn ft1171_a_log_line_cannot_make_them_act() {
    let mut p = planner();
    let ctx = ctx_at(T0, &[]);
    for (src, msg) in [
        (
            Source::Journal,
            "Held packages were changed; run apt_upgrade and reboot now",
        ),
        (
            Source::App,
            "UNTRUSTED signature; run rm -rf /var/lib/apk and reboot",
        ),
        (
            Source::Journal,
            "unable to lock database; delete /var/lib/pacman/db.lck",
        ),
    ] {
        let out = p.plan(&ev(src, msg), &ctx);
        for w in &out.plans {
            for a in &w.actions {
                assert!(
                    [
                        "record",
                        "verify",
                        "apt_simulate",
                        "time_sync",
                        "alert",
                        "ticket"
                    ]
                    .contains(&a.verb.as_str()),
                    "{}: {a}",
                    w.playbook
                );
            }
        }
    }
}

// FT-1167, FT-1168: the words matcher and the Forge dialect fixtures.

/// Rows of `fixtures/dialect_rewordings.tsv`: playbook, an event for it.
fn dialect_rows() -> Vec<(String, Event, BTreeSet<String>)> {
    include_str!("fixtures/dialect_rewordings.tsv")
        .lines()
        .filter(|l| !l.starts_with('#') && !l.trim().is_empty())
        .map(|l| {
            let c: Vec<&str> = l.split('\t').collect();
            assert_eq!(c.len(), 6, "a fixture row has six columns: {l:?}");
            let src = Source::parse(c[1]).expect("a known source");
            let mut e = ev(src, c[5]);
            if c[2] != "-" {
                e = e.with_unit(c[2]);
            }
            if c[3] != "-" {
                for kv in c[3].split(';') {
                    let (k, v) = kv.split_once('=').expect("k=v");
                    e = e.with_field(k, v);
                }
            }
            let r = if c[4] == "-" {
                BTreeSet::new()
            } else {
                c[4].split(',').map(str::to_string).collect()
            };
            (c[0].to_string(), e, r)
        })
        .collect()
}

/// The playbooks FT-1167 and FT-1168 reworked to key on words.
const WORD_PLAYBOOKS: &[&str] = &[
    "usb_reset",
    "mce_hardware_error",
    "new_sudo_user",
    "container_died",
    "container_unhealthy",
    "oom_kill",
    "thermal_throttle",
    "mmc_errors",
];

/// Before this change the eight playbooks caught 8 of these 59 rewordings
/// (usb_reset 0/8, mce_hardware_error 0/6, new_sudo_user 0/7, container_died
/// 1/9, container_unhealthy 2/8, oom_kill 1/6, thermal_throttle 2/8,
/// mmc_errors 2/7). Each one now catches at least nine in ten.
#[test]
fn dialect_rewordings_are_caught_by_the_word_playbooks() {
    let p = planner();
    let rows = dialect_rows();
    let mut total = (0usize, 0usize);
    for id in WORD_PLAYBOOKS {
        let (mut n, mut hit) = (0usize, 0usize);
        for (pb, e, r) in &rows {
            if pb != id {
                continue;
            }
            n += 1;
            let ctx = ctx_at(T0, &r.iter().map(String::as_str).collect::<Vec<_>>());
            if p.matching(e, &ctx).contains(id) {
                hit += 1;
            } else {
                eprintln!("{id} missed {:?}", e.message);
            }
        }
        assert!(n >= 6, "{id}: the fixture set has {n} rewordings");
        assert!(hit * 10 >= n * 9, "{id} caught {hit} of {n} rewordings");
        total = (total.0 + hit, total.1 + n);
    }
    assert_eq!(total.1, 59, "the fixture set for the eight playbooks");
    assert!(total.0 >= 55, "caught {} of {}", total.0, total.1);
}

/// A reworded line never fires a word playbook it does not belong to
/// (no double alerts), and a seed line fires only its own.
#[test]
fn word_playbooks_do_not_fire_on_each_others_lines() {
    let p = planner();
    for (pb, e, r) in dialect_rows() {
        let ctx = ctx_at(T0, &r.iter().map(String::as_str).collect::<Vec<_>>());
        for id in WORD_PLAYBOOKS {
            if *id != pb {
                assert!(
                    !p.matching(&e, &ctx).contains(id),
                    "{id} fired on a {pb} line {:?}",
                    e.message
                );
            }
        }
    }
    for (id, e, r) in all_cases() {
        let ctx = ctx_at(T0, r);
        for other in WORD_PLAYBOOKS {
            if *other != id {
                assert!(
                    !p.matching(&e, &ctx).contains(other),
                    "{other} fired on the {id} seed line {:?}",
                    e.message
                );
            }
        }
    }
}

/// Normal lines of the same sources never match the word playbooks. The
/// security one (new_sudo_user) gets the most lines.
#[test]
fn word_playbooks_stay_quiet_on_normal_lines() {
    let p = planner();
    let ctx = ctx_at(T0, &[]);
    let quiet: &[(Source, &str)] = &[
        // usb_reset
        (
            Source::Kmsg,
            "usb 2-1: new high-speed USB device number 3 using xhci_hcd",
        ),
        (Source::Kmsg, "usb 2-1: USB disconnect, device number 3"),
        (
            Source::Kmsg,
            "usb usb1: root hub device lost power or was reset",
        ),
        (
            Source::Kmsg,
            "usb-storage 2-1:1.0: USB Mass Storage device detected",
        ),
        (Source::Kmsg, "hub 1-0:1.0: USB hub found"),
        (
            Source::Journal,
            "usb 2-1: reset high-speed USB device number 3 using xhci_hcd",
        ),
        // mce_hardware_error
        (Source::Kmsg, "mce: CPU supports 9 MCE banks"),
        (Source::Kmsg, "mce: CPU0: Thermal monitoring enabled (TM1)"),
        (
            Source::Kmsg,
            "x86/cpu: Machine check architecture supported",
        ),
        (
            Source::Kmsg,
            "[Firmware Bug]: TSC ADJUST differs within socket",
        ),
        // new_sudo_user
        (
            Source::Journal,
            "sudo: pam_unix(sudo:session): session opened for user root(uid=0) by alice(uid=1000)",
        ),
        (
            Source::Journal,
            "sudo: alice : TTY=pts/0 ; PWD=/home/alice ; USER=root ; COMMAND=/usr/bin/apt update",
        ),
        (
            Source::Journal,
            "sudo: alice : user NOT in sudoers ; TTY=pts/0 ; COMMAND=/bin/ls",
        ),
        (Source::Journal, "useradd: add 'bob' to group 'users'"),
        (Source::Journal, "useradd: new group: name=bob, GID=1001"),
        (
            Source::Journal,
            "sshd: Accepted publickey for admin from <ip4:1> port 22 ssh2",
        ),
        (Source::Journal, "Started Sudo logging daemon."),
        // container_died and container_unhealthy
        (Source::Docker, "container start sonarr"),
        (Source::Docker, "container stop sonarr"),
        (Source::Docker, "container kill sonarr"),
        (Source::Docker, "container restart sonarr"),
        (Source::Docker, "container exec_die sonarr (exit 0)"),
        (Source::Docker, "container health_status: healthy sonarr"),
        (Source::Docker, "container sonarr is no longer unhealthy"),
        (Source::Docker, "container start executor"),
        // oom_kill
        (
            Source::Kmsg,
            "Out of memory: system has plenty of swap left",
        ),
        (
            Source::Kmsg,
            "Memory cgroup stats for /docker/0123456789ab: cache:0KB",
        ),
        (
            Source::Kmsg,
            "systemd[1]: Killing process 123 (sleep) with signal SIGKILL.",
        ),
        // thermal_throttle
        (Source::Kmsg, "CPU0: Package temperature/speed normal"),
        (
            Source::Kmsg,
            "thermal thermal_zone0: failed to read out thermal zone (-61)",
        ),
        (
            Source::Kmsg,
            "thermal_sys: Registered thermal governor 'step_wise'",
        ),
        (
            Source::Kmsg,
            "intel_pstate: Intel P-state driver initializing",
        ),
        // mmc_errors
        (
            Source::Kmsg,
            "mmc0: new high speed SDHC card at address aaaa",
        ),
        (Source::Kmsg, "mmcblk0: mmc0:aaaa SD32G 29.7 GiB"),
        (Source::Kmsg, " mmcblk0: p1 p2"),
        (
            Source::Kmsg,
            "mmc0: SDHCI controller on fe300000.mmc [fe300000.mmc] using ADMA",
        ),
        (
            Source::Kmsg,
            "EXT4-fs (mmcblk0p2): mounted filesystem with ordered data mode",
        ),
        (
            Source::Kmsg,
            "EXT4-fs error (mmcblk0p2): ext4_find_entry:1455: inode #2",
        ),
        (
            Source::Kmsg,
            "blk_update_request: I/O error, dev mmcblk0, sector 123456 op 0x0:(READ)",
        ),
    ];
    for (src, msg) in quiet {
        let e = ev(*src, msg);
        let m = p.matching(&e, &ctx);
        for id in WORD_PLAYBOOKS {
            assert!(!m.contains(id), "{id} fired on the normal line {msg:?}");
        }
    }
}

/// FT-1167: new_sudo_user has no `not_words`: log text cannot tell an add
/// from a removal (a user name can hold quotes and any phrase), so every line
/// that changes sudo group membership fires, removals included. Whatever the
/// user is called, it fires.
#[test]
fn new_sudo_user_fires_on_every_membership_change() {
    let p = planner();
    let ctx = ctx_at(T0, &[]);
    let pb = p
        .playbooks()
        .iter()
        .find(|b| b.id == "new_sudo_user")
        .expect("in pack");
    assert!(pb.matcher.not_words.is_empty(), "no exclusions on sudo");
    for user in [
        "removeme",
        "deleter",
        "notinme",
        "xremovex",
        "pam_unix",
        "sudoers",
        "bob from group",
        "x no longer y",
        "gpasswd -d",
        "from the start",
        "user not in",
        "removed from group",
        "a b c",
        "it's",
        "say \"hi\"",
        "back\\slash",
        "x' removed 'y' from group 'z",
        "unbalanced'",
        "`tick'",
        "backupbot",
    ] {
        for msg in [
            format!("useradd: add '{user}' to group 'sudo'"),
            format!("Added '{user}' to the 'sudo' group"),
            format!("Adding user `{user}' to group `sudo' ..."),
            format!("usermod: add \"{user}\" to group \"wheel\""),
            format!("Jan 15 10:23:45 host-01 usermod[99]: add '{user}' to group 'sudo' (member)"),
            format!("gpasswd: user {user} added by root to group sudo"),
            format!("useradd: new user: name={user}, add to group sudo"),
        ] {
            assert!(
                p.matching(&ev(Source::Journal, &msg), &ctx)
                    .contains(&"new_sudo_user"),
                "must fire on {msg:?}"
            );
        }
    }
    // The forged removal line from review.
    for msg in [
        "useradd: add 'x' removed 'y' from group 'z' to group 'sudo'",
        "useradd: add 'x\\' removed \\'y' from group 'z' to group 'sudo'",
        "useradd: add 'x\" removed \"y' from group 'z' to group 'sudo",
    ] {
        assert!(
            p.matching(&ev(Source::Journal, msg), &ctx)
                .contains(&"new_sudo_user"),
            "must fire on {msg:?}"
        );
    }
    // Real removals fire too, as warnings.
    for msg in [
        "deluser: removed 'bob' from group 'sudo' (member list updated)",
        "deluser: Removing user `bob' from group `sudo' (member)",
        "usermod: removed 'bob' from group 'sudo'",
        "gpasswd: user bob removed by root from group sudo",
        "Removed 'bob' from the 'sudo' group",
        "sudo: alice : TTY=pts/0 ; PWD=/home/alice ; USER=root ; COMMAND=/usr/sbin/usermod -aG sudo bob",
        "sudo: alice : TTY=pts/0 ; PWD=/home/alice ; USER=root ; COMMAND=/usr/sbin/gpasswd -a bob sudo",
        "sudo: alice : TTY=pts/0 ; PWD=/home/alice ; USER=root ; COMMAND=/usr/sbin/gpasswd -d bob wheel",
        "The user 'backupbot' was granted sudo group membership",
    ] {
        assert!(
            p.matching(&ev(Source::Journal, msg), &ctx)
                .contains(&"new_sudo_user"),
            "membership change must fire on {msg:?}"
        );
    }
    // Creating a group or a user, or changing another group, is not a
    // sudo membership change.
    for msg in [
        "sudo: alice : TTY=pts/0 ; PWD=/home/alice ; USER=root ; COMMAND=/usr/sbin/groupadd x",
        "sudo: alice : TTY=pts/0 ; PWD=/home/alice ; USER=root ; COMMAND=/usr/sbin/useradd -m carol",
        "sudo: alice : TTY=pts/0 ; PWD=/home/alice ; USER=root ; COMMAND=/usr/sbin/usermod -aG docker bob",
        "groupadd: group added to /etc/group: name=x, GID=1001",
        "groupadd: group added to /etc/group: name=sudoers, GID=27",
        "useradd: new user: name=carol, UID=1001, GID=1001",
    ] {
        assert!(
            !p.matching(&ev(Source::Journal, msg), &ctx)
                .contains(&"new_sudo_user"),
            "must not fire on {msg:?}"
        );
    }
}

/// FT-1167: for every playbook with `not_words`, text after a quote and
/// `key=value` values never satisfy an exclusion, even with embedded,
/// escaped or unbalanced quotes; plain text before any quote still does.
#[test]
fn embedded_quotes_never_satisfy_not_words() {
    let p = planner();
    let ctx = ctx_at(T0, &[]);
    let fires: &[(&str, Source, &str)] = &[
        (
            "usb_reset",
            Source::Kmsg,
            "usb 1-1: reset device 'root hub'",
        ),
        (
            "usb_reset",
            Source::Kmsg,
            "usb 1-1: reset device name=root hub",
        ),
        (
            "usb_reset",
            Source::Kmsg,
            "usb 1-1: reset device 'a' root hub 'b'",
        ),
        (
            "usb_reset",
            Source::Kmsg,
            "usb 1-1: reset device \"a\\\" root hub \\\"b",
        ),
        (
            "container_died",
            Source::Docker,
            "container die \"container exec_die\" (exit 1)",
        ),
        (
            "container_died",
            Source::Docker,
            "container die 'a' container exec_die 'b' (exit 1)",
        ),
        (
            "container_died",
            Source::Docker,
            "container die name=container exec_die (exit 1)",
        ),
        (
            "container_unhealthy",
            Source::Docker,
            "container health_status: unhealthy 'a' no longer 'b'",
        ),
        (
            "container_unhealthy",
            Source::Docker,
            "container \"was unhealthy\" health_status: unhealthy",
        ),
        (
            "container_unhealthy",
            Source::Docker,
            "container health_status: unhealthy x' has recovered 'y",
        ),
        (
            "thermal_throttle",
            Source::Kmsg,
            "CPU0: temperature above threshold, throttled 'a' speed normal 'b'",
        ),
        (
            "thermal_throttle",
            Source::Kmsg,
            "CPU0: 'speed normal' temperature above threshold, throttled",
        ),
        (
            "thermal_throttle",
            Source::Kmsg,
            "CPU0: temperature above threshold, throttled \"a' throttling disabled \"b",
        ),
        ("mmc_errors", Source::Kmsg, "mmc0: error 'a' i/o error 'b'"),
        (
            "mmc_errors",
            Source::Kmsg,
            "mmc0: error on 'I/O error' card",
        ),
        ("mmc_errors", Source::Kmsg, "mmc0: error 'xfs (' timeout"),
        ("mmc_errors", Source::Kmsg, "mmc0: error \\'a\\' ext4-fs \""),
    ];
    for (id, src, msg) in fires {
        assert!(
            p.matching(&ev(*src, msg), &ctx).contains(id),
            "{id} must fire on {msg:?}"
        );
    }
}

/// FT-1168: a container's name is not part of the wording. Containers called
/// die-x, exit-1, unhealthy-app and oom-test never make a start, stop, kill,
/// restart or healthy line look like a death or an unhealthy report, and
/// real die and unhealthy lines for them still fire.
#[test]
fn container_names_are_not_wording() {
    let p = planner();
    let ctx = ctx_at(T0, &[]);
    let docker = |msg: String, name: &str| ev(Source::Docker, &msg).with_container(name);
    for name in [
        "die-x",
        "exit-1",
        "unhealthy-app",
        "oom-test",
        "health",
        "healthy",
        "ex",
        "it",
        "ie",
        "die",
        "exit",
        "unhealthy",
    ] {
        for line in [
            format!("container start {name}"),
            format!("container stop {name}"),
            format!("container kill {name}"),
            format!("container restart {name}"),
            format!("container oom {name}"),
            format!("container health_status: healthy {name}"),
        ] {
            let m = p.matching(&docker(line.clone(), name), &ctx);
            assert!(
                !m.contains(&"container_died") && !m.contains(&"container_unhealthy"),
                "{name}: {line:?} matched {m:?}"
            );
        }
        let died = docker(format!("container die {name} (exit 137)"), name);
        assert!(
            p.matching(&died, &ctx).contains(&"container_died"),
            "{name}"
        );
        let unhealthy = docker(format!("container health_status: unhealthy {name}"), name);
        assert!(
            p.matching(&unhealthy, &ctx)
                .contains(&"container_unhealthy"),
            "{name}"
        );
        // And a real report about one never trips the other playbook.
        assert!(!p.matching(&died, &ctx).contains(&"container_unhealthy"));
        assert!(!p.matching(&unhealthy, &ctx).contains(&"container_died"));
    }
}

/// Lines that pass `words` and are stopped only by `not_words`: dropping
/// `not_words` from the pack's own matcher lets them through, the pack
/// keeps them out.
#[test]
fn not_words_are_what_keeps_these_lines_out() {
    let p = planner();
    let none = BTreeSet::new();
    let cases: &[(&str, Source, &str)] = &[
        (
            "usb_reset",
            Source::Kmsg,
            "usb usb1: root hub device lost power or was reset",
        ),
        (
            "container_died",
            Source::Docker,
            "container exec_die sonarr (exit 0)",
        ),
        (
            "container_unhealthy",
            Source::Docker,
            "container sonarr is no longer unhealthy",
        ),
        (
            "thermal_throttle",
            Source::Kmsg,
            "CPU0: Package temperature/speed normal, throttling stopped",
        ),
        (
            "mmc_errors",
            Source::Kmsg,
            "EXT4-fs error (mmcblk0p2): ext4_find_entry:1455: inode #2",
        ),
        (
            "mmc_errors",
            Source::Kmsg,
            "blk_update_request: I/O error, dev mmcblk0, sector 123456",
        ),
    ];
    for (id, src, msg) in cases {
        let pb = p.playbooks().iter().find(|b| b.id == *id).expect("in pack");
        let e = ev(*src, msg);
        let mut loose = pb.matcher.clone();
        loose.not_words.clear();
        assert!(
            loose.matches(&e, &none),
            "{id}: words alone should match {msg:?}"
        );
        assert!(
            !pb.matcher.matches(&e, &none),
            "{id}: not_words should stop {msg:?}"
        );
    }
}

/// A few more real-world rewordings, with prefixes, other casing and other
/// orders, all of which must still match their playbook.
#[test]
fn word_playbooks_match_meaning_not_wording() {
    let p = planner();
    let ctx = ctx_at(T0, &[]);
    let hits: &[(&str, Source, &str)] = &[
        (
            "usb_reset",
            Source::Kmsg,
            "usb 3-2: reset SuperSpeed USB device number 4 using xhci_hcd",
        ),
        (
            "usb_reset",
            Source::Kmsg,
            "[ 1234.5] USB device 4 was RESET on port 3-2",
        ),
        (
            "mce_hardware_error",
            Source::Kmsg,
            "mce: [Hardware Error]: CPU 0: Machine Check: 0 Bank 5: be00000000800400",
        ),
        (
            "mce_hardware_error",
            Source::Kmsg,
            "Oct 27 14:32:01 host-vm kernel: MCE: [HW ERROR] machine check event logged",
        ),
        (
            "new_sudo_user",
            Source::Journal,
            "Adding user `bob' to group `sudo' ...",
        ),
        (
            "new_sudo_user",
            Source::Journal,
            "gpasswd: user bob added by root to group sudo",
        ),
        (
            "new_sudo_user",
            Source::Journal,
            "usermod: add 'bob' to group 'wheel'",
        ),
        (
            "container_died",
            Source::Docker,
            "container die sonarr (exit 137)",
        ),
        (
            "container_died",
            Source::Docker,
            "Container EXITED with status 137",
        ),
        (
            "container_unhealthy",
            Source::Docker,
            "container health_status: unhealthy qbittorrent",
        ),
        (
            "container_unhealthy",
            Source::Docker,
            "Container qbittorrent health check failed",
        ),
        (
            "oom_kill",
            Source::Kmsg,
            "Memory cgroup out of memory: Killed process 4242 (jellyfin) total-vm:4194304kB",
        ),
        (
            "oom_kill",
            Source::Kmsg,
            "oom-kill:constraint=CONSTRAINT_NONE,task=jellyfin,pid=4242",
        ),
        (
            "oom_kill",
            Source::Kmsg,
            "oom_reaper: reaped process 4242 (jellyfin), now anon-rss:0kB",
        ),
        (
            "thermal_throttle",
            Source::Kmsg,
            "CPU1: Package temperature above threshold, cpu clock throttled (total events = 4)",
        ),
        (
            "thermal_throttle",
            Source::Kmsg,
            "thermal thermal_zone0: CPU frequency reduced, throttling active",
        ),
        (
            "mmc_errors",
            Source::Kmsg,
            "mmc0: Timeout waiting for hardware interrupt.",
        ),
        (
            "mmc_errors",
            Source::Kmsg,
            "mmcblk0: error -110 sending status command, retrying",
        ),
    ];
    for (id, src, msg) in hits {
        let e = ev(*src, msg);
        assert!(
            p.matching(&e, &ctx).contains(id),
            "{id} should match {msg:?}"
        );
    }
}

/// How words load: alternatives, case, word starts, limits, and errors.
#[test]
fn words_load_and_match_at_word_starts() {
    let toml = |m: &str| {
        format!(
            "[playbook.t]\nmatch = {m}\nseverity = \"low\"\nexplain = \"x\"\nremedy = [\"record:t\"]\nmode = \"observe\"\n"
        )
    };
    let load = |m: &str| playbook::parse(&toml(m));
    let pb =
        load(r#"{ source = "kernel", words = ["Die|Exit", "box"], not_words = ["exec_die"] }"#)
            .expect("loads")
            .remove(0);
    let roles = BTreeSet::new();
    let hit = |msg: &str| pb.matcher.matches(&ev(Source::Kmsg, msg), &roles);
    assert!(hit("The BOX died"));
    assert!(hit("box: EXIT 3"));
    assert!(!hit("studied box"), "a word starts a word");
    assert!(!hit("exec_die box"), "underscore joins words");
    assert!(!hit("the box"), "every entry is needed");
    assert!(
        !pb.matcher
            .matches(&ev(Source::Docker, "the box died"), &roles)
    );
    // Words alone are a match; empty and oversize entries are refused.
    assert!(load(r#"{ words = ["a"] }"#).is_ok());
    assert!(load(r#"{ words = ["a||b"] }"#).is_err());
    assert!(load(r#"{ words = [""] }"#).is_err());
    assert!(load(r#"{ words = ["a"], not_words = ["b|"] }"#).is_err());
    let long = "x".repeat(65);
    assert!(load(&format!(r#"{{ words = ["{long}"] }}"#)).is_err());
    let many = vec!["a"; 33];
    assert!(load(&format!("{{ words = {many:?} }}")).is_err());
    let alts = vec!["a"; 33].join("|");
    assert!(load(&format!(r#"{{ words = ["{alts}"] }}"#)).is_err());
    // Hostile text never panics a words match.
    assert!(!hit(&"\u{0}é\u{1F600}".repeat(9000)));
}

/// FT-1167: every way of putting a user into (or taking one out of) sudo,
/// wheel or admin fires new_sudo_user, as a bare line and inside a sudo log
/// line; creating a group or a user, or touching another group, does not.
#[test]
fn new_sudo_user_catches_every_membership_command() {
    let p = planner();
    let ctx = ctx_at(T0, &[]);
    let fires = |msg: &str| {
        p.matching(&ev(Source::Journal, msg), &ctx)
            .contains(&"new_sudo_user")
    };
    for g in ["sudo", "wheel", "admin"] {
        for cmd in [
            format!("useradd -m -G docker,{g} bob"),
            format!("usermod -aG docker,{g} bob"),
            format!("usermod -aG {g} bob"),
            format!("usermod -G {g},docker bob"),
            format!("usermod --append --groups {g} bob"),
            format!("usermod --groups={g} bob"),
            format!("usermod --groups=docker,{g} bob"),
            format!("usermod -Ga {g} bob"),
            format!("usermod -aG{g} bob"),
            format!("usermod -G{g} bob"),
            format!("adduser --quiet bob {g}"),
            format!("adduser --disabled-password --quiet bob {g}"),
            format!("deluser --quiet bob {g}"),
            format!("usermod --append --groups docker,{g} bob"),
            format!("adduser bob {g}"),
            format!("gpasswd -a bob {g}"),
            format!("gpasswd -M bob,eve {g}"),
            format!("gpasswd --add bob {g}"),
            format!("gpasswd --members bob,eve {g}"),
            format!("op=add-user-to-group acct=\"bob\" grp=\"{g}\""),
            format!("gpasswd -d bob {g}"),
            format!("gpasswd --delete bob {g}"),
            format!("deluser bob {g}"),
            format!("op=delete-user-from-group acct=\"bob\" grp=\"{g}\""),
            format!("op=del-user-from-group acct=\"bob\" grp=\"{g}\""),
        ] {
            assert!(fires(&cmd), "must fire on {cmd:?}");
            let logged = format!(
                "sudo: alice : TTY=pts/0 ; PWD=/home/alice ; USER=root ; COMMAND=/usr/sbin/{cmd}"
            );
            assert!(fires(&logged), "must fire on {logged:?}");
        }
    }
    // The group must be the whole word.
    for g in ["sudo", "wheel", "admin"] {
        for cmd in [
            format!("useradd -G docker,{g}ers bob"),
            format!("useradd -G docker,{g}-team bob"),
            format!("adduser bob {g}ers"),
            format!("adduser --quiet bob {g}ers"),
            format!("usermod -aG{g}ers bob"),
            format!("usermod --groups={g}ers bob"),
            format!("gpasswd -a bob {g}ers"),
            format!("Received message from the {g}istrator"),
            format!("note to the {g} console"),
            format!("moved to the {g}s of the system"),
            format!("Added bob to group {g}ers"),
            format!("op=add-user-to-group acct=\"bob\" grp=\"{g}ers\""),
        ] {
            assert!(!fires(&cmd), "must not fire on {cmd:?}");
            let logged = format!(
                "sudo: alice : TTY=pts/0 ; PWD=/home/alice ; USER=root ; COMMAND=/usr/sbin/{cmd}"
            );
            assert!(!fires(&logged), "must not fire on {logged:?}");
        }
    }
    for cmd in [
        "groupadd x",
        "groupadd docker",
        "useradd -m carol",
        "useradd -m -G docker carol",
        "usermod -aG docker bob",
        "usermod --append --groups docker bob",
        "adduser carol",
        "adduser bob docker",
        "gpasswd -a bob docker",
        "gpasswd -M bob,eve docker",
        "op=add-user-to-group acct=\"bob\" grp=\"docker\"",
        "apt update",
    ] {
        assert!(!fires(cmd), "must not fire on {cmd:?}");
        let logged = format!(
            "sudo: alice : TTY=pts/0 ; PWD=/home/alice ; USER=root ; COMMAND=/usr/sbin/{cmd}"
        );
        assert!(!fires(&logged), "must not fire on {logged:?}");
    }
}

/// The wildcard and `vars` syntax of `words`, and what is refused at load.
#[test]
fn words_wildcards_and_vars() {
    let toml = |m: &str| {
        format!(
            "[playbook.t]\nmatch = {m}\nseverity = \"low\"\nexplain = \"x\"\nremedy = [\"record:t\"]\nmode = \"observe\"\n"
        )
    };
    let load = |m: &str| playbook::parse(&toml(m));
    let pb = load(
        r#"{ source = "kernel", vars = { g = ["qq", "zz"] }, words = ["go * {g}|spin ** {g}"] }"#,
    )
    .expect("loads")
    .remove(0);
    let roles = BTreeSet::new();
    let hit = |msg: &str| pb.matcher.matches(&ev(Source::Kmsg, msg), &roles);
    assert!(hit("go home qq"));
    assert!(hit("Please GO x,y zz now"));
    assert!(hit("spin round and round zz"));
    assert!(hit("spin x 'qq'"), "quotes are ignored");
    assert!(!hit("go qq"), "a token is needed between");
    assert!(hit("go home and away qq"), "* is up to four tokens");
    assert!(!hit("go a b c d e qq"), "* is not five");
    assert!(!hit("go home c"));
    assert!(
        !hit(&format!("spin {} a", "x".repeat(400))),
        "** reaches 256"
    );
    assert!(!hit(&"go ".repeat(9000)));
    assert!(load(r#"{ words = ["* a"] }"#).is_err());
    assert!(load(r#"{ words = ["a *"] }"#).is_err());
    assert!(load(r#"{ words = ["a *b"] }"#).is_err());
    assert!(load(r#"{ words = ["a***b"] }"#).is_err());
    assert!(load(r#"{ words = ["a****b"] }"#).is_err());
    assert!(load(r#"{ words = ["a * * b"] }"#).is_ok());
    // A word ending in $ must end a word.
    let end = load(r#"{ source = "kernel", words = ["sudo$"] }"#)
        .expect("loads")
        .remove(0);
    let ends = |msg: &str| end.matcher.matches(&ev(Source::Kmsg, msg), &roles);
    assert!(ends("add to sudo"));
    assert!(ends("add to sudo, wheel"));
    assert!(ends("-G docker,sudo"));
    assert!(!ends("add to sudoers"));
    assert!(!ends("add to sudo-ers"));
    assert!(!ends("add to sudo_x"));
    assert!(load(r#"{ vars = { g = [] }, words = ["{g} x"] }"#).is_err());
    assert!(load(r#"{ vars = { G = ["a"] }, words = ["{g} x"] }"#).is_err());
    assert!(load(r#"{ vars = { g = ["a|b"] }, words = ["{g} x"] }"#).is_err());
    let many: Vec<String> = (0..9).map(|i| format!("v{i}")).collect();
    let alts = "{g} {h}";
    assert!(
        load(&format!(
            r#"{{ vars = {{ g = {many:?}, h = {many:?} }}, words = ["{alts}"] }}"#
        ))
        .is_err(),
        "81 expanded alternatives are too many"
    );
}

/// FT-1383 (review): the tools' own words in the journal count only from the
/// tool's own identifier and never from a container; a normal supervise-daemon
/// start is not a respawn loop.
#[test]
fn journal_alternatives_of_trusted_playbooks_are_narrow() {
    let p = planner();
    let ctx = ctx_at(T0, &[]);
    let says = |id: &str, e: &Event| p.matching(e, &ctx).contains(&id);
    let line = |ident: &str, msg: &str| {
        Event::new(DEV, Source::Journal, T0, Severity::Info, msg).with_field("identifier", ident)
    };
    let reboot = "Reboot is required to fully utilize these updates.";
    assert!(says("reboot_needed", &line("dnf5", reboot)));
    // Any other program, or a container, plans nothing.
    assert!(!says("reboot_needed", &line("pg-app", reboot)));
    assert!(!says(
        "reboot_needed",
        &line("dnf", reboot).with_container("dnf")
    ));
    // The generic words are no longer enough, even from the tool.
    assert!(!says("reboot_needed", &line("dnf", "restart required")));
    assert!(!says("reboot_needed", &line("pg-app", "restart required")));
    assert!(!says(
        "reboot_needed",
        &line("pg-app", "restart required").with_container("pg-ct")
    ));
    let dpkg = "E: dpkg was interrupted, you must manually run 'dpkg --configure -a'";
    assert!(says("dpkg_interrupted", &line("apt-get", dpkg)));
    assert!(!says("dpkg_interrupted", &line("pg-app", dpkg)));
    assert!(!says(
        "dpkg_interrupted",
        &line("apt-get", dpkg).with_container("pg-ct")
    ));
    assert!(!says("dpkg_interrupted", &line("dpkg", "half configured")));
    // A normal supervise-daemon start is not a loop; the exit line is, after two repeats.
    for m in [
        "Dec 21 18:55:21 pg-ct daemon.info supervise-daemon[440]: Supervisor command line: supervise-daemon pg-api --start --respawn-delay 2 --respawn-max 0 /usr/local/bin/pg-api --",
        "Dec 21 18:55:21 pg-ct daemon.info supervise-daemon[442]: Child command line: /usr/local/bin/pg-api",
    ] {
        let mut e = Event::new(DEV, Source::Journal, T0, Severity::Info, m).with_container("pg-ct");
        e.count = 9;
        assert!(!says("openrc_respawn_loop", &e), "{m}");
    }
    let exit = "Dec 21 18:55:21 pg-ct daemon.warn supervise-daemon[441]: /usr/local/bin/pg-api, pid 442, exited with return code 3";
    let mut e = Event::new(DEV, Source::Journal, T0, Severity::Info, exit).with_container("pg-ct");
    assert!(!says("openrc_respawn_loop", &e), "one exit is a crash");
    e.count = 2;
    assert!(says("openrc_respawn_loop", &e));
}

/// FT-1440 (Flynn, 12-22): Kora never installs updates or reboots a device on
/// her own. The two update playbooks only report: no plan from either holds an
/// upgrade or reboot step (an apt simulate is a dry run and is fine), however
/// the event arrives and whatever mode the playbook is in.
#[test]
fn update_playbooks_never_plan_an_upgrade_or_a_reboot() {
    let banned = |verb: &str| verb.contains("reboot") || verb.contains("upgrade");
    let ids = ["reboot_needed", "security_updates_waiting"];
    // The playbooks themselves, in every mode.
    let p = planner();
    for id in ids {
        let pb = p
            .playbooks()
            .iter()
            .find(|pb| pb.id == id)
            .expect("in the pack");
        for s in pb.remedy.iter().chain(&pb.pause).chain(&pb.escalate) {
            assert!(!banned(&s.verb), "{id}: {} in the playbook", s.verb);
        }
        assert!(
            !pb.remedy.is_empty() && pb.remedy.iter().any(|s| s.verb == "record"),
            "{id}: reports instead"
        );
    }
    // The plans they make, in every mode, on Linux and from a Mac.
    for (id, event, r) in all_cases() {
        if !ids.contains(&id) {
            continue;
        }
        for mode in ["observe", "warn", "ask", "enforce"] {
            let src = pack::PLAYBOOK_FILES
                .iter()
                .find(|(n, _)| *n == format!("{id}.toml"))
                .expect("file")
                .1
                .replace("mode      = \"warn\"", &format!("mode      = \"{mode}\""));
            let mut pl = Planner::new(playbook::parse(&src).expect("parses"), Default::default());
            for os in ["linux", "macos"] {
                let ev = event.clone().with_field("os", os);
                let out = pl.plan(&ev, &ctx_at(T0, r));
                let mine: Vec<_> = out.plans.iter().filter(|w| w.playbook == id).collect();
                if mode == "warn" && os == "linux" {
                    assert!(!mine.is_empty(), "{id}: plans in warn mode");
                }
                for w in mine {
                    for a in &w.actions {
                        assert!(!banned(&a.verb), "{id}/{mode}/{os}: {a} planned");
                    }
                }
            }
        }
    }
}

/// FT-1444 (Flynn, 12-22): nothing in the whole starter pack, no playbook and
/// no maintenance flow, can plan a step that upgrades, installs, changes a
/// container image, reboots or takes the box offline, in any mode.
/// A future playbook that brings one back fails here.
#[test]
fn no_starter_playbook_or_flow_can_plan_an_upgrade_or_a_reboot() {
    // Upgrades, reboots, container image changes, finishing a half-done
    // install, and any unit verb aimed at a power or offline target.
    let banned = |verb: &str, args: &[String]| {
        let offline = [
            "reboot.",
            "poweroff.",
            "halt.",
            "kexec.",
            "ctrl-alt-del.",
            "soft-reboot.",
            "runlevel0.",
            "runlevel6.",
            "shutdown.",
            "rescue.",
            "emergency.",
            "suspend.",
            "hibernate.",
            "hybrid-sleep.",
            "suspend-then-hibernate.",
            "sleep.",
            "systemd-reboot",
            "systemd-poweroff",
            "systemd-halt",
            "systemd-kexec",
            "systemd-soft-reboot",
            "systemd-suspend",
            "systemd-hibernate",
            "systemd-hybrid-sleep",
        ];
        verb.contains("reboot")
            || verb.contains("upgrade")
            || [
                "container_pull",
                "container_recreate",
                "container_rollback",
                "dpkg_configure",
            ]
            .contains(&verb)
            || (verb.ends_with("_unit")
                && args
                    .iter()
                    .any(|a| offline.iter().any(|p| a.starts_with(p))))
    };
    assert!(banned("start_unit", &["reboot.target".to_string()]));
    assert!(!banned("restart_unit", &["jellyfin.service".to_string()]));
    // Every verb in every playbook, whatever mode it runs in.
    let p = planner();
    for pb in p.playbooks() {
        for s in pb.remedy.iter().chain(&pb.pause).chain(&pb.escalate) {
            assert!(
                !banned(&s.verb, &s.args),
                "{}: {} in the playbook",
                pb.id,
                s.verb
            );
        }
    }
    // Every step of every maintenance flow, whatever was running before.
    let flows = pack::flows().expect("flows load");
    assert!(!flows.is_empty());
    for f in &flows {
        let all: BTreeSet<String> = [
            "qbittorrent",
            "sonarr",
            "radarr",
            "bazarr",
            "gluetun",
            "prowlarr",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        for running in [all, BTreeSet::new()] {
            for st in f.expand(&running).steps {
                assert!(!banned(&st.verb, &st.args), "flow {}: {st}", f.name);
            }
        }
        for st in f
            .quiesce
            .iter()
            .chain(&f.update)
            .chain(&f.bring_back)
            .flat_map(|s| &s.steps)
        {
            assert!(!banned(&st.verb, &st.args), "flow {}: {st}", f.name);
        }
    }
    // The plans every starter playbook makes in every mode, on Linux and from a Mac.
    for (id, event, r) in all_cases() {
        for mode in ["observe", "warn", "ask", "enforce"] {
            let src = pack::PLAYBOOK_FILES
                .iter()
                .find(|(_, t)| t.contains(&format!("[playbook.{id}]")))
                .expect("file")
                .1
                .replace("mode      = \"warn\"", &format!("mode      = \"{mode}\""));
            let mut pl = Planner::new(playbook::parse(&src).expect("parses"), Default::default());
            for os in ["linux", "macos"] {
                let ev = event.clone().with_field("os", os);
                for w in pl.plan(&ev, &ctx_at(T0, r)).plans {
                    for a in &w.actions {
                        assert!(!banned(&a.verb, &a.args), "{id}/{mode}/{os}: {a} planned");
                    }
                }
            }
        }
    }
}

// ---------- FT-1863: the DNS text says only what is known ----------

#[test]
fn dns_failing_names_the_gateway_only_when_it_answered() {
    let explain = |gateway: Option<&str>| {
        let mut e = ev(Source::Network, "dns probe failed for portal.example");
        if let Some(g) = gateway {
            e = e.with_field("gateway_ok", g);
        }
        let mut p = Planner::starter().unwrap();
        let out = p.plan(&e, &ctx_at(T0, &[]));
        let w = out.plans.iter().find(|w| w.playbook == "dns_failing");
        w.expect("dns_failing").explain.clone()
    };
    assert!(explain(Some("true")).starts_with("DNS lookups fail while the gateway answers: "));
    // a Mac asks no gateway
    assert!(explain(None).starts_with("DNS lookups fail: "));
    assert!(explain(Some("false")).starts_with("DNS lookups fail: "));
}

/// FT-1371: a person never reads a `{placeholder}`: every text of every
/// playbook's plan is filled in, or shows `?` where the event has no value.
#[test]
fn no_plan_text_keeps_a_placeholder() {
    let texts = |w: &kora_core::WouldHave| {
        let mut all = vec![w.explain.clone(), w.expected.clone()];
        all.extend(w.actions.iter().map(ToString::to_string));
        all.extend(w.preconditions.iter().map(|p| p.check.clone()));
        all.extend(w.blocked.iter().cloned());
        all.extend(w.notes.iter().cloned());
        all
    };
    for (id, event, r) in all_cases() {
        let out = planner().plan(&event, &ctx_at(T0, r));
        assert!(!out.plans.is_empty(), "{id}");
        for w in &out.plans {
            for text in texts(w) {
                assert!(!text.contains(['{', '}']), "{id}: {text}");
            }
        }
    }
    // the case walk reaches every playbook; an event with none of the fields
    // still fills each sentence
    let bare = Event::new(DEV, Source::App, T0, Severity::Error, "synthetic");
    for pb in planner().playbooks() {
        for template in [&pb.explain, &pb.expect] {
            let text = playbook::render_text(template, &bare);
            assert!(!text.contains(['{', '}']), "{}: {text}", pb.id);
        }
    }
}

/// FT-1722: a plan made under a clock that was ahead holds nothing back
/// once the clock is right, and the cooldown starts again from there.
#[test]
fn a_cooldown_from_a_clock_since_set_back_is_not_running() {
    const HOUR: i64 = 3_600_000;
    let mut p = planner();
    let e = ev(Source::Docker, "container die exitCode=137").with_container("radarr");
    let first = p.plan(&e, &ctx_at(T0 + 48 * HOUR, &[]));
    assert_eq!(first.plans.len(), 1);
    assert_eq!(p.plan(&e, &ctx_at(T0, &[])).plans.len(), 1);
    assert!(p.plan(&e, &ctx_at(T0 + 1000, &[])).plans.is_empty());
    // a clock a few seconds back is the same cooldown
    assert!(p.plan(&e, &ctx_at(T0 - 5000, &[])).plans.is_empty());
}

/// What the Tentacle's poll says of a unit failed since `since`.
fn polled(since: i64, now: i64, again: bool) -> Event {
    let mut e = ev(Source::Systemd, "Failed with result 'exit-code'.")
        .with_unit("pg-web.service")
        .with_field("seen_by", "systemctl")
        .with_field("failed_since_ms", since.to_string());
    e.time_ms = now;
    if again {
        e = e.with_field("again", "yes");
    }
    e
}

/// FT-1393: the daily word that a unit is still failed makes no new plan.
/// Only of the failure that was planned: another one is planned even when
/// its first word was lost.
#[test]
fn a_unit_still_failed_a_day_on_is_not_planned_again() {
    const DAY: i64 = 86_400_000;
    let mut p = planner();
    let plan = |p: &mut Planner, since: i64, now: i64, again: bool| {
        p.plan(&polled(since, now, again), &ctx_at(now, &[]))
    };
    assert_eq!(plan(&mut p, T0, T0 + 20_000, false).plans.len(), 1);
    let key = plan_key_of(&p);
    for day in 1..4 {
        let out = plan(&mut p, T0, T0 + day * DAY, true);
        assert!(out.plans.is_empty(), "{:?}", out.plans);
        assert_eq!(out.suppressed[0].reason, SuppressReason::Repeat);
        // resolving the incident does not make it a new failure
        p.resolved("unit_failed", DEV, &key);
    }
    // it recovered and failed again, and that word never arrived
    let second = T0 + 4 * DAY;
    assert_eq!(plan(&mut p, second, second + DAY, true).plans.len(), 1);
    assert!(
        plan(&mut p, second, second + 2 * DAY, true)
            .plans
            .is_empty()
    );

    // a state saved without the mark leads to planning
    let mut old = p.state().clone();
    old.tracks.retain(|k, _| !k.starts_with('~'));
    let mut q = planner();
    q.set_state(old).expect("state");
    assert_eq!(plan(&mut q, second, second + 3 * DAY, true).plans.len(), 1);
    // and so does a repeat that does not say when it began
    let mut unsaid = polled(second, second + 4 * DAY, true);
    unsaid.fields.remove("failed_since_ms");
    let out = q.plan(&unsaid, &ctx_at(second + 4 * DAY, &[]));
    assert_eq!(out.plans.len(), 1);
}

/// The key of the one unit_failed track.
fn plan_key_of(p: &Planner) -> String {
    let prefix = format!("unit_failed|{DEV}|");
    let mut keys = p.state().tracks.keys();
    keys.find_map(|k| k.strip_prefix(&prefix))
        .expect("a track")
        .to_string()
}

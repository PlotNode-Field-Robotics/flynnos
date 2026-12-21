//! FT-1383: from what a device really writes, through Tentacle's own labelling
//! (`source`, `unit`, `container`), to the playbook. The playbooks name the
//! source Tentacle gives a line, so a change to either side that breaks the
//! pairing fails here. Every entry is synthetic and in the shape
//! `journalctl -o json` really gives (checked against a real server's journal);
//! addresses are documentation addresses.

use std::collections::BTreeSet;

use kora_core::planner::PlanContext;
use kora_core::{Event, Planner, Source};
use serde_json::json;
use tentacle::collectors::{docker, journal, packages, systemd};

fn hits(e: &Event) -> Vec<String> {
    let p = Planner::starter().expect("pack loads");
    let ctx = PlanContext {
        now_ms: e.time_ms,
        roles: BTreeSet::new(),
        ..PlanContext::default()
    };
    p.matching(e, &ctx).into_iter().map(String::from).collect()
}

fn entry(v: serde_json::Value) -> Event {
    journal::parse_line("DV-0", v.to_string().as_bytes())
        .expect("an entry")
        .event
}

/// A line the system manager (PID 1) wrote about a unit.
fn from_pid1(message: &str, unit: &str, priority: &str) -> serde_json::Value {
    json!({
        "_PID": "1", "_SYSTEMD_UNIT": "init.scope", "_COMM": "systemd",
        "_TRANSPORT": "journal", "SYSLOG_IDENTIFIER": "systemd",
        "PRIORITY": priority, "MESSAGE": message, "UNIT": unit,
        "__REALTIME_TIMESTAMP": "1797879422837393",
    })
}

/// A line a container's Docker journald log driver wrote.
fn from_container(message: &str, name: &str) -> serde_json::Value {
    json!({
        "_PID": "1989", "_COMM": "dockerd", "_SYSTEMD_UNIT": "docker.service",
        "_TRANSPORT": "journal", "SYSLOG_IDENTIFIER": name, "CONTAINER_NAME": name,
        "PRIORITY": "6", "MESSAGE": message,
        "__REALTIME_TIMESTAMP": "1797879322339168",
    })
}

#[test]
fn ordering_cycle_lines_reach_the_playbook_as_systemd_or_journal() {
    // As the exam saw it: systemd names the units (UNIT is a list of two).
    let cyc = entry(json!({
        "_PID": "1", "_SYSTEMD_UNIT": "init.scope", "_COMM": "systemd",
        "_TRANSPORT": "journal", "SYSLOG_IDENTIFIER": "systemd", "PRIORITY": "3",
        "UNIT": ["pg-alpha.service", "pg-beta.service"],
        "MESSAGE": "pg-beta.service: Found ordering cycle: pg-alpha.service/start after pg-beta.service/start - after pg-alpha.service",
    }));
    assert_eq!(cyc.source, Source::Systemd);
    assert!(hits(&cyc).contains(&"service_order_cycle".into()));
    // The line with no unit stays a journal line.
    let tail = entry(json!({
        "_PID": "1", "_SYSTEMD_UNIT": "init.scope", "_COMM": "systemd",
        "_TRANSPORT": "journal", "SYSLOG_IDENTIFIER": "systemd", "PRIORITY": "4",
        "MESSAGE": "Requested transaction contains an unfixable cyclic ordering dependency: Transaction order is cyclic. See system logs for details.",
    }));
    assert_eq!(tail.source, Source::Journal);
    assert!(hits(&tail).contains(&"service_order_cycle".into()));
}

#[test]
fn alpine_lines_in_a_container_log_reach_their_playbooks() {
    for (msg, want) in [
        (
            "Dec 21 18:55:21 pg-ct daemon.info supervise-daemon[440]: Supervisor command line: supervise-daemon pg-api --start --respawn-delay 2 --respawn-max 0 /usr/local/bin/pg-api --",
            "openrc_respawn_loop",
        ),
        (
            "Dec 21 18:57:50 pg-ct user.notice pg-apk: WARNING: updating and opening http://192.0.2.40/alpine/v3.25/main/x86_64/APKINDEX.tar.gz: Operation timed out",
            "alpine_repo_unreachable",
        ),
        (
            "Dec 21 18:57:50 pg-ct user.err pg-apk: ERROR: unable to select packages:",
            "alpine_pkg_missing",
        ),
        (
            "Dec 21 18:57:50 pg-ct user.err pg-apk: ERROR: http://192.0.2.40/alpine/v3.25/main: UNTRUSTED signature",
            "apk_untrusted_key",
        ),
        (
            "Dec 21 18:55:21 pg-ct daemon.err openrc[12]:  * status: crashed",
            "openrc_service_crashed",
        ),
    ] {
        let e = entry(from_container(msg, "pg-ct"));
        assert_eq!(e.source, Source::Journal, "{want}");
        assert!(
            hits(&e).contains(&want.to_string()),
            "{want}: {:?}",
            hits(&e)
        );
    }
    // A repository line that reports success is not a fault.
    let ok = entry(from_container(
        "Dec 21 18:58:01 pg-ct user.notice pg-apk: v3.25.1 [http://192.0.2.40/alpine/v3.25/main]",
        "pg-ct",
    ));
    assert!(!hits(&ok).contains(&"alpine_repo_unreachable".into()));
}

#[test]
fn a_crash_loop_is_named_whichever_way_it_shows() {
    // Restart=always with the start limit off: one line per restart. Tentacle
    // folds repeats into one event with a count, which the playbook reads.
    let mut counter = entry(from_pid1(
        "Scheduled restart job, restart counter is at 1.",
        "pg-crashloop.service",
        "6",
    ));
    assert_eq!(counter.source, Source::Systemd);
    assert!(!hits(&counter).contains(&"restart_loop".into()));
    counter.count = 24;
    assert!(hits(&counter).contains(&"restart_loop".into()));
    // The default start limit gives up.
    let limit = entry(from_pid1(
        "Failed with result 'start-limit-hit'.",
        "pg-crashloop.service",
        "4",
    ));
    assert!(hits(&limit).contains(&"restart_loop".into()));
    let too_quick = entry(from_pid1(
        "Start request repeated too quickly.",
        "pg-crashloop.service",
        "3",
    ));
    assert!(hits(&too_quick).contains(&"restart_loop".into()));
    // Tentacle's own systemctl poll sees NRestarts climbing.
    let mut t = systemd::Tracker::new();
    let mut out = Vec::new();
    let unit = |n: u64| systemd::UnitState {
        id: "pg-crashloop.service".into(),
        active: "activating".into(),
        result: "exit-code".into(),
        restarts: n,
    };
    t.update("DV-0", 1_000, &[unit(0)], 3, 600_000, &mut out);
    t.update("DV-0", 31_000, &[unit(8)], 3, 600_000, &mut out);
    let looped = out
        .iter()
        .find(|e| e.message.starts_with("restart loop"))
        .expect("the poll names the loop");
    assert!(hits(looped).contains(&"restart_loop".into()));
}

#[test]
fn tentacles_own_events_reach_their_playbooks() {
    let p = packages::Pending {
        updates: 3,
        security: 2,
        kept_back: 1,
        ..packages::Pending::default()
    };
    let evs = packages::events("DV-0", 1_000, packages::Manager::Apt, &p, true, true);
    let all: BTreeSet<String> = evs.iter().flat_map(hits).collect();
    for want in [
        "reboot_needed",
        "dpkg_interrupted",
        "security_updates_waiting",
        "held_packages",
    ] {
        assert!(all.contains(want), "{want} in {all:?}");
    }
}

#[test]
fn the_tools_own_words_in_the_journal_reach_reboot_and_dpkg() {
    // As the exam saw dnf say it (a command's output through the journal).
    let reboot = entry(json!({
        "_PID": "2201", "_SYSTEMD_UNIT": "session-14.scope", "_COMM": "dnf5",
        "_TRANSPORT": "stdout", "SYSLOG_IDENTIFIER": "pg-needs-restarting", "PRIORITY": "6",
        "MESSAGE": "Reboot is required to fully utilize these updates.",
    }));
    assert!(hits(&reboot).contains(&"reboot_needed".into()));
    let dpkg = entry(json!({
        "_PID": "2202", "_SYSTEMD_UNIT": "session-14.scope", "_COMM": "dpkg",
        "_TRANSPORT": "stdout", "SYSLOG_IDENTIFIER": "pg-dpkg", "PRIORITY": "6",
        "MESSAGE": "dpkg: error processing package pg-broken (--install):",
    }));
    assert!(hits(&dpkg).contains(&"dpkg_interrupted".into()));
    // Not a line about something else.
    let other = entry(json!({
        "_PID": "2203", "_TRANSPORT": "stdout", "SYSLOG_IDENTIFIER": "app", "PRIORITY": "6",
        "MESSAGE": "Reading package lists... Done",
    }));
    let h = hits(&other);
    assert!(!h.contains(&"reboot_needed".into()) && !h.contains(&"dpkg_interrupted".into()));
}

#[test]
fn docker_health_and_death_events_reach_their_playbooks() {
    let unhealthy = docker::parse_event(
        "DV-0",
        br#"{"Type":"container","Action":"health_status: unhealthy","Actor":{"Attributes":{"name":"pg-unhealthy","image":"pg-image"}},"timeNano":1797879322000000000}"#,
    )
    .expect("an event");
    assert_eq!(unhealthy.source, Source::Docker);
    assert!(hits(&unhealthy).contains(&"container_unhealthy".into()));
    let healthy = docker::parse_event(
        "DV-0",
        br#"{"Type":"container","Action":"health_status: healthy","Actor":{"Attributes":{"name":"pg-unhealthy"}},"timeNano":1797879322000000000}"#,
    )
    .expect("an event");
    assert!(!hits(&healthy).contains(&"container_unhealthy".into()));
    let died = docker::parse_event(
        "DV-0",
        br#"{"Type":"container","Action":"die","Actor":{"Attributes":{"name":"pg-app","exitCode":"137"}},"timeNano":1797879322000000000}"#,
    )
    .expect("an event");
    assert!(hits(&died).contains(&"container_died".into()));
}

/// The table: the sources each playbook names. A new playbook must be added
/// here, so someone checks that Tentacle really gives that source for the line.
/// `kernel` is `kmsg` (Tentacle's /dev/kmsg reader, or the journal's kernel
/// transport); `journal` is any program's text (service output, syslog, a
/// container's log, macOS unified log); `systemd` only what systemd itself
/// wrote or Tentacle's own systemctl poll; `app` Tentacle's own checks.
#[test]
fn every_playbook_names_the_sources_tentacle_gives() {
    use Source::*;
    let table: &[(&str, &[Source])] = &[
        ("alpine_pkg_missing", &[Journal]),
        ("alpine_repo_unreachable", &[Journal]),
        ("apk_untrusted_key", &[Journal]),
        ("apt_sources_broken", &[Packages]),
        ("backup_silent", &[Metrics]),
        ("clock_drift", &[Network]),
        ("clock_jump", &[Journal]),
        ("collector_stalled", &[App]),
        ("conflicting_packages", &[Journal]),
        ("container_died", &[Docker]),
        ("container_unhealthy", &[Docker]),
        ("disk_filling_trend", &[Metrics]),
        ("disk_io_errors", &[Kmsg]),
        ("dns_failing", &[Network]),
        ("dpkg_interrupted", &[Packages, Journal]),
        ("ext4_errors", &[Kmsg]),
        ("failed_login_burst", &[Journal]),
        ("fs_readonly", &[Kmsg]),
        ("heartbeat_missing", &[App]),
        ("held_package_block", &[Journal]),
        ("held_packages", &[Packages]),
        ("jellyfin_down", &[App]),
        ("kvmd_down", &[Systemd]),
        ("link_flapping", &[Kmsg]),
        ("login_new_network", &[Journal]),
        ("mac_battery_service", &[Metrics]),
        ("mac_kernel_panic", &[Journal]),
        ("mac_launchd_crash_loop", &[Systemd]),
        ("mac_posture_off", &[Packages]),
        ("mac_smart_failing", &[Smart]),
        ("mac_updates_waiting", &[Packages]),
        ("mce_edac", &[Kmsg]),
        ("mce_hardware_error", &[Kmsg]),
        // No producer yet: nothing writes this line. The source is the design's.
        ("media_maintenance", &[App]),
        ("memory_leak_trend", &[Metrics]),
        ("mmc_errors", &[Kmsg]),
        ("mount_missing", &[Systemd]),
        ("msd_filling", &[Metrics]),
        // No producer yet.
        ("new_ssh_key", &[App]),
        ("new_sudo_user", &[Journal]),
        ("new_template", &[Metrics]),
        ("oom_kill", &[Kmsg]),
        ("openrc_respawn_loop", &[Journal]),
        ("openrc_service_crashed", &[Journal]),
        ("pacman_db_locked", &[Journal]),
        ("pacman_keyring_error", &[Journal]),
        ("pacman_mirror_unreachable", &[Journal]),
        ("pi_throttled", &[Metrics]),
        ("pi_undervoltage", &[Kmsg]),
        ("reboot_needed", &[Packages, Journal]),
        ("restart_loop", &[Systemd]),
        ("security_updates_waiting", &[Packages]),
        ("segfault_burst", &[Kmsg]),
        ("service_order_cycle", &[Journal, Systemd]),
        ("smart_worsening", &[Smart]),
        ("spool_near_full", &[App]),
        // No producer yet.
        ("stream_stutter_io", &[App]),
        ("thermal_throttle", &[Kmsg]),
        ("timer_missed", &[Metrics]),
        ("unit_failed", &[Systemd]),
        ("usb_drive_dropped", &[Kmsg]),
        ("usb_reset", &[Kmsg]),
        // No producer yet.
        ("version_skew", &[App]),
        ("vpn_down_qbittorrent", &[App]),
    ];
    let p = Planner::starter().expect("pack loads");
    let mut seen = BTreeSet::new();
    for pb in p.playbooks() {
        let row = table
            .iter()
            .find(|(id, _)| *id == pb.id)
            .unwrap_or_else(|| panic!("{} has no row in the source table", pb.id));
        assert_eq!(pb.matcher.sources, row.1, "{}", pb.id);
        seen.insert(pb.id.clone());
    }
    for (id, _) in table {
        assert!(seen.contains(*id), "{id} is in the table but not the pack");
    }
}

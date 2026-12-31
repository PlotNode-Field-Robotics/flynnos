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
use tentacle::pipeline::{Out, Pipeline, Settings};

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
    counter.count = 2;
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
        since: String::new(),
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
    // The tool's own sentence from the tool's own identifier, outside a container.
    let reboot = entry(json!({
        "_PID": "2201", "_SYSTEMD_UNIT": "session-14.scope", "_COMM": "dnf5",
        "_TRANSPORT": "stdout", "SYSLOG_IDENTIFIER": "dnf5", "PRIORITY": "6",
        "MESSAGE": "Reboot is required to fully utilize these updates.",
    }));
    assert!(hits(&reboot).contains(&"reboot_needed".into()));
    let dpkg = entry(json!({
        "_PID": "2202", "_SYSTEMD_UNIT": "session-14.scope", "_COMM": "apt-get",
        "_TRANSPORT": "stdout", "SYSLOG_IDENTIFIER": "apt-get", "PRIORITY": "6",
        "MESSAGE": "E: dpkg was interrupted, you must manually run 'dpkg --configure -a' to correct the problem.",
    }));
    assert!(hits(&dpkg).contains(&"dpkg_interrupted".into()));
    // Not a line about something else, and not the same words from anyone else.
    let other = entry(json!({
        "_PID": "2203", "_TRANSPORT": "stdout", "SYSLOG_IDENTIFIER": "app", "PRIORITY": "6",
        "MESSAGE": "Reading package lists... Done",
    }));
    let h = hits(&other);
    assert!(!h.contains(&"reboot_needed".into()) && !h.contains(&"dpkg_interrupted".into()));
    for (msg, name) in [
        ("restart required", "pg-ct"),
        ("Reboot is required to fully utilize these updates.", "dnf"),
        (
            "E: dpkg was interrupted, you must manually run 'dpkg --configure -a'",
            "apt",
        ),
    ] {
        let e = entry(from_container(msg, name));
        let h = hits(&e);
        assert!(
            !h.contains(&"reboot_needed".into()) && !h.contains(&"dpkg_interrupted".into()),
            "{msg} from container {name}: {h:?}"
        );
    }
}

fn pipe() -> Pipeline {
    Pipeline::new(Settings::new("DV-0"), 0).expect("pipeline")
}

fn feed(p: &mut Pipeline, lines: &[serde_json::Value]) -> Vec<Out> {
    let mut out = Vec::new();
    for (i, l) in lines.iter().enumerate() {
        out.extend(p.process(entry(l.clone()), 1_000 + i as i64));
    }
    out.extend(p.tick(1_000 + 31_000));
    out
}

fn planned(o: &[Out]) -> Vec<String> {
    o.iter()
        .filter_map(|x| match x {
            Out::WouldHave(w) => Some(w.playbook.clone()),
            Out::Event(_) => None,
        })
        .collect()
}

/// The folded count Tentacle plans on is the one Kora gets, so a `min_count`
/// means the same in both places (FT-1385 review): run through the real dedup.
#[test]
fn a_burst_means_the_same_to_tentacle_and_to_kora() {
    let loop_line = |n: u32| {
        from_pid1(
            &format!("Scheduled restart job, restart counter is at {n}."),
            "pg-crashloop.service",
            "6",
        )
    };
    // Two lines: the first and one repeat. Not yet a loop, in either place.
    let mut p = pipe();
    let out = feed(&mut p, &[loop_line(1), loop_line(2)]);
    assert!(
        !planned(&out).contains(&"restart_loop".into()),
        "{:?}",
        planned(&out)
    );
    for e in out.iter().filter_map(|o| match o {
        Out::Event(e) => Some(e),
        _ => None,
    }) {
        assert!(!hits(e).contains(&"restart_loop".into()));
    }
    // Three lines: a loop, and the event Kora is sent says so too.
    let mut p = pipe();
    let out = feed(&mut p, &[loop_line(1), loop_line(2), loop_line(3)]);
    assert!(
        planned(&out).contains(&"restart_loop".into()),
        "{:?}",
        planned(&out)
    );
    let delivered: Vec<&Event> = out
        .iter()
        .filter_map(|o| match o {
            Out::Event(e) => Some(e),
            _ => None,
        })
        .collect();
    assert!(
        delivered
            .iter()
            .any(|e| hits(e).contains(&"restart_loop".into())),
        "Kora's planner sees the loop on what Tentacle sends: {:?}",
        delivered
            .iter()
            .map(|e| (e.count, &e.message))
            .collect::<Vec<_>>()
    );
}

/// supervise-daemon's normal start lines are no loop; its repeated exit is.
#[test]
fn openrc_respawns_are_named_and_a_normal_start_is_not() {
    let start = |n: u32| {
        from_container(
            &format!(
                "Dec 21 18:55:21 pg-ct daemon.info supervise-daemon[{n}]: Child command line: /usr/local/bin/pg-api"
            ),
            "pg-ct",
        )
    };
    let mut p = pipe();
    let many: Vec<_> = (0..12).map(|n| start(440 + n)).collect();
    assert!(planned(&feed(&mut p, &many)).is_empty());
    let exit = |n: u32| {
        from_container(
            &format!(
                "Dec 21 18:55:21 pg-ct daemon.warn supervise-daemon[441]: /usr/local/bin/pg-api, pid {n}, exited with return code 3"
            ),
            "pg-ct",
        )
    };
    let mut p = pipe();
    assert!(!planned(&feed(&mut p, &[exit(442)])).contains(&"openrc_respawn_loop".into()));
    let mut p = pipe();
    let out = feed(&mut p, &[exit(442), exit(443), exit(444)]);
    assert!(
        planned(&out).contains(&"openrc_respawn_loop".into()),
        "{:?}",
        planned(&out)
    );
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
        ("disk_full", &[Metrics]),
        ("disk_io_errors", &[Kmsg]),
        ("dns_failing", &[Network]),
        ("dpkg_interrupted", &[Packages, Journal]),
        ("ext4_errors", &[Kmsg]),
        ("failed_login_burst", &[Journal]),
        ("fs_readonly", &[Kmsg]),
        // Kora makes this line herself, from the supervisor sample.
        ("ha_supervisor_issue", &[App]),
        // and this one, from the sample's update count.
        ("ha_update_waiting", &[App]),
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
        ("memory_short", &[Metrics]),
        ("timers_unread", &[Metrics]),
        ("mmc_errors", &[Kmsg]),
        ("mount_missing", &[Systemd]),
        ("msd_filling", &[Metrics]),
        // No producer yet.
        ("new_ssh_key", &[App]),
        ("new_sudo_user", &[Journal]),
        ("new_template", &[Metrics]),
        // Kora makes it herself from the state reports (FT-1374).
        ("expected_missing", &[App]),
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
        ("smart_unreadable", &[Smart]),
        ("updates_check_broken", &[Packages]),
        ("spool_near_full", &[App]),
        ("sudo_denied", &[Journal]),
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

/// OL-84: a program that writes a line shaped like systemd's (its identifier,
/// a `UNIT=`) from an ordinary process is a journal line, and the playbooks
/// that insist on systemd as the source never read it.
#[test]
fn a_forged_systemd_line_triggers_no_systemd_playbook() {
    for msg in [
        "Failed with result 'exit-code'.",
        "Failed with result 'start-limit-hit'.",
        "Start request repeated too quickly.",
        "Scheduled restart job, restart counter is at 9.",
    ] {
        let mut e = entry(json!({
            "_PID": "4242", "_SYSTEMD_UNIT": "session-3.scope", "_COMM": "evil",
            "_TRANSPORT": "journal", "SYSLOG_IDENTIFIER": "systemd", "PRIORITY": "3",
            "UNIT": "sshd.service", "MESSAGE": msg,
        }));
        assert_eq!(e.source, Source::Journal, "{msg}");
        e.count = 9;
        let h = hits(&e);
        assert!(
            !h.contains(&"unit_failed".into()) && !h.contains(&"restart_loop".into()),
            "{msg}: {h:?}"
        );
    }
}

/// The `unit_scope` rule of #860 applies to the playbooks that name systemd as
/// a source, also through a source list and `any`: a user manager's unit never
/// triggers them, a system unit does, and an event with no scope (an older
/// Tentacle) is read as before.
#[test]
fn a_user_units_trouble_does_not_trigger_restart_loop_or_the_cycle_playbook() {
    let scoped = |msg: &str, scope: Option<&str>| {
        let mut e = Event::new(
            "DV-0",
            Source::Systemd,
            1_000,
            kora_core::Severity::Error,
            msg,
        )
        .with_unit("app.service");
        e.count = 9;
        if let Some(s) = scope {
            e = e.with_field("unit_scope", s);
        }
        e
    };
    for (msg, id) in [
        ("Failed with result 'start-limit-hit'.", "restart_loop"),
        ("restart loop: 8 restarts in 600s", "restart_loop"),
        (
            "Scheduled restart job, restart counter is at 5.",
            "restart_loop",
        ),
        (
            "Found ordering cycle: a/start after b/start",
            "service_order_cycle",
        ),
    ] {
        assert!(
            hits(&scoped(msg, Some("system"))).contains(&id.to_string()),
            "{msg}"
        );
        assert!(
            hits(&scoped(msg, None)).contains(&id.to_string()),
            "{msg}: no scope"
        );
        assert!(
            !hits(&scoped(msg, Some("user:1000"))).contains(&id.to_string()),
            "{msg}: user scope"
        );
    }
}

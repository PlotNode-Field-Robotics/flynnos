//! FT-1218, FT-1191: the Forge dialect-fuzz misses. Lines in other styles
//! (a syslog or journal prefix, field order and punctuation changed, other
//! wording) must still match the playbook they belong to, and a line about
//! something else must not. All data is synthetic.

use std::collections::BTreeSet;

use kora_core::Planner;
use kora_core::logprefix;
use kora_core::planner::PlanContext;
use kora_core::wire::{Event, Severity, Source};

const T0: i64 = 1_797_000_000_000;

fn ev(src: Source, msg: &str) -> Event {
    Event::new("DV-99", src, T0, Severity::Error, msg)
}

fn fires(id: &str, e: &Event) -> bool {
    let p = Planner::starter().expect("the starter pack loads");
    let ctx = PlanContext {
        now_ms: T0,
        roles: BTreeSet::new(),
        ..PlanContext::default()
    };
    p.matching(e, &ctx).contains(&id)
}

fn login(msg: &str) -> Event {
    ev(Source::Journal, msg).with_field("network_new", "true")
}

/// (playbook, source, lines that must match, lines that must not).
type Row = (
    &'static str,
    Source,
    &'static [&'static str],
    &'static [&'static str],
);

const ROWS: &[Row] = &[
    (
        "clock_jump",
        Source::Journal,
        &[
            "Clock change detected. Flushing caches.",
            "Kernel log: Clock change detected. Flushing caches.",
            "System log: Detected clock change. Flushing caches.",
            "[pid=5678 comm=journald] clock-change detected on sda1; flushing caches",
            "Oct 27 14:32:01 host01 systemd-journald[200]: Time jumped backwards, rotating.",
        ],
        &[
            "Time synchronized to the server",
            "Started Network Time Synchronization.",
            "clock offset 0.2 ms within limits",
        ],
    ),
    (
        "disk_io_errors",
        Source::Kmsg,
        &[
            "blk_update_request: I/O error, dev sdb, sector 123456 op 0x0:(READ)",
            "I/O error on device sdb at sector 123456 (READ)",
            "sdb: I/O error reading sector 123456 (READ), flags 0x0",
            "I/O error on sdb: sector 123456 (READ)",
            "Buffer I/O error on dev sdb1, logical block 0, async page read",
            "[ 123.456789] kernel: blk_update_request: I/O error, dev sdb, sector 9",
        ],
        &[
            "tty: I/O error on console",
            "devpts: I/O error on pty 3",
            "blocking I/O error on socket",
            "EXT4-fs (sdb1): mounted filesystem with ordered data mode",
            "ata1: SATA link up 6.0 Gbps",
        ],
    ),
    (
        "ext4_errors",
        Source::Kmsg,
        &[
            "EXT4-fs error (device sdb1): ext4_find_entry:1455: inode #2: comm ls: reading directory lblock 0",
            "2023-10-27T14:32:01.123456Z host01.example.invalid Kmsg: EXT4-fs error (device sdb1): ext4_find_entry:1455: inode #2",
            "Oct 27 14:32:01 host01.example.invalid Kmsg: EXT4-fs error (device sdb1): ext4_find_entry:1455: inode #2",
            "Oct  7 04:32:01 host01 kernel: EXT4-fs error (device sdb1): ext4_lookup:1700: inode #2",
            "kernel: EXT4-fs error (device sdb1): ext4_lookup:1700: inode #2",
        ],
        &[
            "EXT4-fs (sdb1): mounted filesystem with ordered data mode",
            "Oct 27 14:32:01 host01 kernel: EXT4-fs (sdb1): re-mounted. Opts: errors=remount-ro",
            "ls: cannot access x: EXT4-fs error",
        ],
    ),
    (
        "fs_readonly",
        Source::Kmsg,
        &[
            "EXT4-fs (sdb1): Remounting filesystem read-only",
            "sdb1: EXT4-fs remounting filesystem read-only.",
            "EXT4-fs: remounting sdb1 read-only",
            "EXT4-fs (device=sdb1) (pid=1234 comm=ext4fs): remounting filesystem read-only",
            "Jan 15 10:23:45 host01 Kmsg: EXT4-fs (sdb1): Remounting filesystem read-only",
            "EXT4-fs (sdb1): filesystem remounted in read-only mode",
            "EXT4-fs (sdb1): Re-mounted read-only after an error",
        ],
        &[
            "EXT4-fs (sdb1): re-mounted. Opts: (null)",
            "EXT4-fs (sdb1): re-mounted. Opts: errors=remount-ro",
            "EXT4-fs (sdb1): filesystem remounted in read-write mode",
            "systemd[1]: Remounted Root and Kernel File Systems.",
            "EXT4-fs (sdb1): Remounting filesystem read-write",
            "systemd[1]: Starting Remount Root and Kernel File Systems...",
        ],
    ),
    (
        "mce_edac",
        Source::Kmsg,
        &[
            "EDAC MC0: 1 CE memory read error on CPU_SrcID#0_Ha#0_Chan#1_DIMM#0 (channel:1 slot:0 page:0x12345)",
            "Jan 15 10:23:45 host01 systemd-journald[123]: EDAC MC0: 1 CE memory read error on DIMM#0",
            "Jan 15 10:23:45 host01 kmsg[0]: EDAC MC0: 1 CE memory read error on DIMM#0",
            "Error detected on DIMM#0 (channel:1, slot:0) for CPU_SrcID#0_Ha#0_Chan#1: 1 CE memory read fault on MC0.",
            "EDAC MC0: 1 UE memory read error on DIMM#1",
        ],
        &[
            "EDAC MC: Ver: 3.0.0",
            "Jan 15 10:23:45 host01 kernel: EDAC MC0: Giving out device to module sb_edac controller",
            "mce: CPU supports 9 MCE banks",
        ],
    ),
    (
        "new_sudo_user",
        Source::Journal,
        &[
            "user bob was removed from the admin group",
            "Jan 15 10:23:45 host01 usermod[99]: add 'bob' to group 'wheel'",
        ],
        &[
            "'backupbot' was added to 'sudo' group",
            "webapp: user bob added to admin group",
            "'backupbot' was added to 'users' group",
            "note to the sudo console",
            "bob was added to sudoers group",
        ],
    ),
    (
        "oom_kill",
        Source::Kmsg,
        &[
            "Out of memory: Killed process 4242 (jellyfin) total-vm:4194304kB",
            "OOM: Killed process 4242 (jellyfin) total-vm:4194304kB, anon-rss:2097152kB",
        ],
        &[
            "oom_score_adj of process 4242 set to 100",
            "Killed process 4242 (jellyfin) by user",
            "zoom: killed process 4242",
            "room: reaped the old items",
        ],
    ),
    (
        "pacman_db_locked",
        Source::Journal,
        &[
            "error: failed to init transaction (unable to lock database)",
            "Error: Unable to initialize transaction due to database lock failure.",
            "Failed to start transaction: could not acquire database lock.",
            "init transaction failed due to database lock failure (pid=9012 comm=pacman)",
            "Oct 27 14:32:01 host01 pacman[12]: could not lock database: File exists",
        ],
        &[
            "pacman -Syu: nothing to do",
            "mysqld: database is locked, retrying",
            "app: lock wait timeout exceeded, transaction rolled back",
        ],
    ),
    (
        "pacman_keyring_error",
        Source::Journal,
        &[
            "error: pg-pkg: signature from \"Synthetic Packager\" is unknown trust; required key missing from keyring",
            "fatal: pg-pkg: signature from \"Synthetic Packager\" unrecognized; expected key not found in keyring",
            "error: pg-pkg: could not verify \"Synthetic Packager\" signature; required key absent from keyring",
            "error: pg-pkg: signature from \"Synthetic Packager\" rejected due to missing required key in keyring",
            "error: pg-pkg: signature rejected, missing key in the keyring",
        ],
        &[
            "pacman-key: key in keyring refreshed",
            "gpg: required key in keyring is valid",
            "pacman-key: keyring initialised",
            "gpg: keyring '/etc/pacman.d/gnupg/pubring.kbx' created",
            "ssh-agent: key added to the agent",
        ],
    ),
    (
        "pacman_mirror_unreachable",
        Source::Journal,
        &[
            "error: failed retrieving file 'core.db' from 192.0.2.30 : Connection timed out",
            "Error retrieving core.db from 192.0.2.30: Connection timed out",
            "Failed to fetch core.db from 192.0.2.30: Connection timeout",
            "[ERROR] Failed to retrieve core.db from 192.0.2.30: Connection timed out",
            "FATAL: Unable to fetch 'core.db' from 192.0.2.30 : Connection timed out",
            "Connection timed out while fetching core.db from 192.0.2.30",
            "pacman: timeout while downloading extra.db from 192.0.2.30",
        ],
        &[
            "Fetching core.db from 192.0.2.30: done",
            "Connection timed out while fetching the weather from api.example.invalid",
            "W: Failed to fetch http://mirror.example.invalid/debian/dists/stable/InRelease  Temporary failure",
            "app: failed to retrieve user avatar",
            "pacman -Syu: nothing to do",
        ],
    ),
    (
        "pi_undervoltage",
        Source::Kmsg,
        &[
            "hwmon hwmon1: Undervoltage detected!",
            "hwmon hwmon1: Voltage below threshold!",
            "hwmon hwmon1: Voltage too low!",
            "rpi_firmware: Under-voltage detected! (0x00050005)",
            "Oct 27 14:32:01 host01 kernel: hwmon hwmon1: Undervoltage detected!",
        ],
        &[
            "hwmon hwmon1: Voltage normalised (0x00000000)",
            "hwmon hwmon1: temperature normal",
        ],
    ),
    (
        "restart_loop",
        Source::Systemd,
        &[
            "sonarr.service: Start request repeated too quickly.",
            "The start of sonarr.service was requested too rapidly.",
            "sonarr.service: Start request sent too frequently.",
            "sonarr.service: Start request repeated too soon.",
            "Oct 27 14:32:01 host01 systemd[1]: sonarr.service: Start request repeated too quickly.",
        ],
        &[
            "Started sonarr.service.",
            "sonarr.service: Scheduled restart job, restart counter is at 2.",
            "Starting up too slowly",
        ],
    ),
    (
        "service_order_cycle",
        Source::Journal,
        &[
            "systemd[1]: pg-a.service: Found ordering cycle on pg-b.service/start",
            "systemd[1]: pg-a.service: Ordering cycle detected between pg-a.service and pg-b.service/start",
            "systemd[1]: pg-a.service: Detected a circular dependency involving pg-b.service/start.",
            "Oct 27 14:32:01 host01 systemd[1]: Ordering cycle found for pg-b.service/start.",
        ],
        &[
            "Started pg-a.service.",
            "systemd[1]: pg-a.service: Deactivated successfully.",
        ],
    ),
    (
        "smart_worsening",
        Source::Smart,
        &[
            "Device: /dev/sdb [SAT], SMART Prefailure Attribute: 5 Reallocated_Sector_Ct changed from 100 to 98",
            "SMART Prefailure Attribute 5 (Reallocated_Sector_Ct) on /dev/sdb [SAT] decreased from 100 to 98",
            "Device /dev/sdb [SAT] reported SMART Prefailure Attribute 5 (Reallocated_Sector_Ct) dropped from 100 to 98",
            "Device: /dev/sdb [SAT] SMART Prefailure Attribute: 5 Reallocated_Sector_Ct: 100 -> 98",
            "smartd: SMART Prefailure Attribute: 5 Reallocated_Sector_Ct transitioned from 100 to 98",
        ],
        &[
            "Device: /dev/sdb [SAT], SMART Usage Attribute: 194 Temperature_Celsius changed from 70 to 65",
            "Device: /dev/sdb [SAT], SMART Health Status: OK",
        ],
    ),
    (
        "thermal_throttle",
        Source::Kmsg,
        &[
            "CPU0: Core temperature above threshold, cpu clock throttled (total events = 1)",
            "CPU0: Core temperature over limit, processor clock rate reduced (total occurrences = 1)",
            "thermal thermal_zone0: critical temperature, cpu clock speed lowered",
        ],
        &[
            "CPU0: Core temperature/speed normal",
            "CPU0: Core temperature normal, processor clock rate normal",
            "cpufreq: cpu clock rate reduced by the powersave governor",
        ],
    ),
    (
        "unit_failed",
        Source::Systemd,
        &[
            "jellyfin.service: Failed with result 'exit-code'.",
            "jellyfin.service: Failed with exit status 1.",
            "jellyfin.service: failed with exit-code.",
            "jellyfin.service: exited with result 'exit-code'.",
            "jellyfin.service: Unit entered failed state.",
            "Oct 27 14:32:01 host01 systemd[1]: jellyfin.service: Failed with result 'exit-code'.",
        ],
        &[
            "Started jellyfin.service.",
            "jellyfin.service: Deactivated successfully.",
            "jellyfin.service: Failed to start: no such file",
            "request failed with status 500",
            "api failed with code 3",
        ],
    ),
    (
        "held_package_block",
        Source::Journal,
        &[
            "Held packages were changed and -y was used without --allow-change-held-packages",
            "The held packages were modified and -y was invoked without --allow-change-held-packages",
            "pid=1234 comm=apt uuid=550e8400: Held packages were changed and -y was used without --allow-change-held-packages",
            "Held packages were altered while -y was used without --allow-change-held",
            "Packages were altered while held and the -y flag was provided without --allow-change-held-packages",
        ],
        &[
            "Packages were altered while held by the admin",
            "The following packages have been kept back",
            "apt: held packages are listed in /etc/apt/preferences",
            "Reading package lists... Done",
        ],
    ),
    // FT-1414 to FT-1417: the Alpine and OpenRC misses of Forge round
    // r202612220202. English only (FT-1191); the generic lines the Forge also
    // tried ("application crashed", a kernel panic, "resumption frequency")
    // name no OpenRC or apk wording and stay unmatched on purpose.
    (
        "openrc_service_crashed",
        Source::Journal,
        &[
            " * status: crashed",
            " * status: crashed, no crash dump",
            "rc-service pg-api status=crashed",
            "Dec 21 18:55:21 pg-ct daemon.err rc-service: pg-api status: crashed",
            "Oct 27 14:32:01 host01 openrc[200]: pg-api has crashed",
            "OpenRC: service pg-api crashed",
            "supervise-daemon: pg-api crashed",
        ],
        &[
            "Service pg-api has crashed unexpectedly",
            "gpg-agent daemon crashed",
            "docker daemon crashed",
            "dbus service crashed",
            "status=crashed",
            "Journal subsystem crash detected: status=crashed, process_id=1234, process_name=systemd-journald",
            "systemd-journald: status = crashed",
            "ERROR: Journal crashed",
            "OpenRC: service pg-api has not crashed",
            " * status: started",
            " * status: stopped",
            "OpenRC: service pg-api started without crash",
            "Service pg-api crash reporter is disabled",
            "pg-api: previous run did not crash; status ok",
            "Critical error: application crashed",
            "Kernel panic - not syncing: Fatal exception in journal subsystem",
        ],
    ),
    (
        "openrc_respawn_loop",
        Source::Journal,
        &[
            "supervise-daemon: pg-api respawning too fast, stopping",
            "supervise-daemon: API respawn rate exceeds threshold, halting service",
            "supervise-daemon: pg-api respawn rate excessive, halting",
            "Dec 21 18:55:21 pg-ct daemon.warn supervise-daemon[441]: respawned \"pg-api\" too many times, exiting",
            "supervise-daemon: pg-api too many respawns, giving up",
            "supervise-daemon: pg-api respawn count exceeded the limit",
            "supervise-daemon: pg-api respawning too rapidly, terminating",
        ],
        &[
            "supervise-daemon: respawn rate below threshold",
            "supervise-daemon: pg-api respawn rate normal",
            "supervise-daemon: pg-api --respawn-delay 2 --respawn-max 0",
            "supervise-daemon: Child command line: /usr/local/bin/pg-api",
            "systemd: pg-api respawn rate exceeds threshold",
            "pg-api: respawned too many times",
        ],
    ),
    (
        "apk_untrusted_key",
        Source::Journal,
        &[
            "ERROR: http://192.0.2.40/alpine/v3.25/main: UNTRUSTED signature",
            "FATAL: http://192.0.2.40/alpine/v3.25/main: signature not trusted",
            "fetch http://192.0.2.40/alpine/v3.25/main/x86_64/APKINDEX.tar.gz: untrusted signature",
            "Oct 27 14:32:01 host01 apk[300]: the index signature is not trusted",
            "The signature for http://192.0.2.40/alpine/v3.25/main is untrusted.",
            "apk: repository key is untrusted",
        ],
        &[
            "ERROR: http://192.0.2.40/alpine/v3.25/main: BAD signature",
            "gpg: Good signature from a trusted key",
            "TLS: signature not trusted",
            "http://192.0.2.40/alpine/v3.25/main rejected: signature verification failed.",
            "ssh: host key is not trusted",
            "apk: signature verified",
        ],
    ),
    (
        "alpine_pkg_missing",
        Source::Journal,
        &[
            "ERROR: unable to select packages: pg-not-a-real-package (no such package)",
            "apk: failed to select packages: pg-not-a-real-package (package not found)",
            "apk add: could not resolve package pg-not-a-real-package; no such package exists",
            "FATAL: alpine cannot choose packages: pg-not-a-real-package (package missing)",
            "Oct 27 14:32:01 host01 apk[300]: unable to select packages: pg-x",
        ],
        &[
            "Failed to select packages: pg-not-a-real-package (package not found)",
            "FATAL: cannot choose packages: pg-not-a-real-package (package missing)",
            "E: Unable to locate package pg-not-a-real-package",
            "No match for argument: pg-not-a-real-package",
            "npm: failed to resolve package pg-not-a-real-package: not found",
            "pip: could not resolve package pg-not-a-real-package; no such package exists",
            "ERROR: unable to select a mirror",
            "Failed to resolve host name dl-cdn.example.test",
            "(1/2) Installing pg-package (1.0-r0)",
            "Could not resolve the requested package: ok, found in cache",
            "OK: 12 MiB in 20 packages",
        ],
    ),
];

#[test]
fn reworded_lines_still_match_their_playbook() {
    for (id, src, yes, _) in ROWS {
        for msg in *yes {
            assert!(fires(id, &ev(*src, msg)), "{id} should match {msg:?}");
        }
    }
}

#[test]
fn lines_about_something_else_stay_quiet() {
    for (id, src, _, no) in ROWS {
        for msg in *no {
            assert!(!fires(id, &ev(*src, msg)), "{id} must not match {msg:?}");
        }
    }
}

#[test]
fn login_new_network_takes_the_journal_wordings() {
    for msg in [
        "Accepted publickey for admin from <ip4:3> port 50022 ssh2: ED25519 SHA256:<secret>",
        "Jan 15 10:23:45 server1 sshd[1234]: Accepted publickey for admin from <ip4:3> port 50022 ssh2",
        "sshd[1234] (pid=1234 comm=sshd): Accepted publickey for admin from <ip4:3> port 50022 ssh2",
        "Public key accepted for admin from <ip4:3> port 50022 ssh2",
        "Accepted keyboard-interactive/pam for admin from <ip4:3> port 22 ssh2",
        "Accepted password for admin from <ip4:3> port 22 ssh2",
    ] {
        assert!(fires("login_new_network", &login(msg)), "{msg:?}");
    }
    for msg in [
        "Failed password for admin from <ip4:3> port 22 ssh2",
        "Accepted connection from <ip4:3> port 22",
        "Connection closed by <ip4:3> port 22",
        "Failed password for invalid user accepted x for y from <ip4:3> port 22 ssh2",
        "Disconnected from invalid user accepted x for y from <ip4:3> port 22",
        "error: maximum authentication attempts exceeded for accepted x for y from <ip4:3>",
    ] {
        assert!(!fires("login_new_network", &login(msg)), "{msg:?}");
    }
    // Without the new-network field it is an ordinary login.
    let known = ev(
        Source::Journal,
        "sshd[1]: Accepted publickey for admin from <ip4:3> port 22 ssh2",
    )
    .with_field("network_new", "false");
    assert!(!fires("login_new_network", &known));
}

/// Misses the Forge counted that are not real log wording: the rewrite lost
/// the fact the playbook needs, or is a model artefact, or is not English.
/// They stay unmatched on purpose (FT-1218, FT-1191).
#[test]
fn lossy_rewrites_are_not_matched_on_purpose() {
    let cases: &[(&str, Source, &str)] = &[
        // Forge round r202612210653-30eb558 (FT-1329): a constant name in
        // capitals with underscores for spaces, which no kernel prints.
        (
            "usb_reset",
            Source::Kmsg,
            "PID=12345 COMM=xhci_hcd USB_DEVICE_2-1_RESET_HIGH_SPEED_DEVICE_3",
        ),
        ("conflicting_packages", Source::Journal, "</think>"),
        ("container_unhealthy", Source::Docker, "</think>"),
        (
            "container_unhealthy",
            Source::Docker,
            "Container health status: failing",
        ),
        (
            "mce_hardware_error",
            Source::Kmsg,
            "Event MCE recorded: pid=0 comm=kworker/0:1 device=0000:00:1f.2",
        ),
        (
            "mce_hardware_error",
            Source::Kmsg,
            "MCE fault: pid=0 comm=kworker/0:1 device=0000:00:1f.2",
        ),
        (
            "fs_readonly",
            Source::Kmsg,
            "EXT4-fs on sdb1 is mounting read-only.",
        ),
        (
            "unit_failed",
            Source::Systemd,
            "jellyfin.service: Exit status 1.",
        ),
        (
            "pi_undervoltage",
            Source::Kmsg,
            "hwmon hwmon1: Voltage threshold breached",
        ),
        // Forge round r202612202230-2ded0b9 (FT-1266 to FT-1277): lines that
        // lost the fact the playbook needs, or that no software prints.
        (
            "disk_io_errors",
            Source::Kmsg,
            "Kmsg: sector 123456 READ failed on sdb (pid=1234, comm=unknown, uuid=abc-1234-5678) op 0x0 flags 0x0 phys_seg 1 prio class 0",
        ),
        (
            "ext4_errors",
            Source::Kmsg,
            "Error reading directory lblock 0 for inode #2 (comm ls) in ext4_find_entry:1455 (EXT4-fs) on device sdb1",
        ),
        (
            "fs_readonly",
            Source::Kmsg,
            "EXT4-fs (sdb1): mounting filesystem read-only",
        ),
        (
            "fs_readonly",
            Source::Kmsg,
            "EXT4-fs (sdb1): read-only mount requested after failure",
        ),
        (
            "pacman_db_locked",
            Source::Journal,
            "Failed to start transaction: database lock unavailable.",
        ),
        (
            "restart_loop",
            Source::Systemd,
            "sonarr.service: Service started repeatedly within the time limit.",
        ),
        (
            "service_order_cycle",
            Source::Journal,
            "systemd[1]: A circular dependency detected involving pg-a.service and the start unit of pg-b.service.",
        ),
        (
            "service_order_cycle",
            Source::Journal,
            "systemd[1]: Found a loop in the unit ordering: pg-a.service requires pg-b.service/start, which in turn requires pg-a.service.",
        ),
        (
            "smart_worsening",
            Source::Smart,
            "/dev/sdb [SAT] SMART Prefailure Attribute 5 Reallocated_Sector_Ct changed: 100 to 98",
        ),
        (
            "smart_worsening",
            Source::Smart,
            "Process ID: 5678 Thread ID: 9012 Device: /dev/sdb [SAT] Attribute: 5 Reallocated_Sector_Ct Value shift observed: 100 -> 98",
        ),
        (
            "unit_failed",
            Source::Systemd,
            "jellyfin.service: Result: exit-code.",
        ),
        (
            "unit_failed",
            Source::Systemd,
            "jellyfin.service: Exit status: exit-code.",
        ),
        // Forge rounds r202612210354-9883929 and r202612210429-9883929
        // (FT-1248, FT-1308, FT-1311, FT-1312): rewrites no software prints,
        // or that are about something else (a time zone is not a clock jump).
        (
            "clock_jump",
            Source::Journal,
            "Clock changed. Syncing cache.",
        ),
        (
            "clock_jump",
            Source::Journal,
            "Timezone change detected. Flushing caches.",
        ),
        (
            "mce_edac",
            Source::Kmsg,
            "Memory read CE fault detected on CPU_SrcID#0_Ha#0_Chan#1_DIMM#0, channel:1, slot:0, page:0x12345",
        ),
        (
            "new_sudo_user",
            Source::Journal,
            "process 'backupbot' (pid=4021, comm=backupbot) joined group 'sudo'; uuid=1a2b-3c4d-5e6f",
        ),
        (
            "new_sudo_user",
            Source::Journal,
            "fault: 'backupbot' added to 'sudo' group; pid=4021, comm=backupbot, uuid=1a2b-3c4d-5e6f",
        ),
        (
            "new_sudo_user",
            Source::Journal,
            "'backupbot' added to 'sudo' group",
        ),
        ("new_sudo_user", Source::Journal, "backupbot added to sudo"),
        (
            "pi_undervoltage",
            Source::Kmsg,
            "hwmon hwmon1: Voltage regulation failure detected!",
        ),
        (
            "pi_undervoltage",
            Source::Kmsg,
            "hwmon hwmon1: Voltage drop detected!",
        ),
        // Not English (FT-1191).
        (
            "held_package_block",
            Source::Journal,
            "\u{41f}\u{430}\u{43a}\u{435}\u{442}\u{44b} \u{431}\u{44b}\u{43b}\u{438} \u{438}\u{437}\u{43c}\u{435}\u{43d}\u{435}\u{43d}\u{44b} --allow-change-held-packages",
        ),
    ];
    for (id, src, msg) in cases {
        assert!(!fires(id, &ev(*src, msg)), "{id} must not match {msg:?}");
    }
    assert!(!fires(
        "login_new_network",
        &login("Publik-akzeptiert fuer admin von <ip4:3> port 50022 ssh2")
    ));
    // FT-1298: sshd never prints "Key accepted from"; the real lines all say
    // "Accepted ... for USER from ADDRESS".
    assert!(!fires(
        "login_new_network",
        &login("Key accepted from <ip4:3>:50022 for admin via ssh2 (ED25519 SHA256:<secret>)")
    ));
}

#[test]
fn the_envelope_is_taken_off_once_and_only_when_there_is_one() {
    for (line, want) in [
        (
            "Oct 27 14:32:01 host01 kernel: EXT4-fs error",
            "EXT4-fs error",
        ),
        ("Oct  7 04:32:01 host01 sshd[12]: Accepted x", "Accepted x"),
        ("Oct 27 14:32:01 kernel: x y", "x y"),
        ("2023-10-27T14:32:01.123456Z host01 Kmsg: x y", "x y"),
        ("2023-10-27 14:32:01 host01 Kmsg: x y", "x y"),
        ("2023-10-27 14:32:01 +0000 host01 Kmsg: x y", "x y"),
        ("[  12.345678] kernel: x y", "x y"),
        ("[  12.345678] x y", "x y"),
        ("sshd[1234]: Accepted x", "Accepted x"),
        ("kernel: x y", "x y"),
    ] {
        assert_eq!(logprefix::strip(line), Some(want), "{line:?}");
    }
    for line in [
        "",
        "EXT4-fs error (device sdb1): x",
        "EDAC MC0: 1 CE memory read error",
        "usb 2-1: USB disconnect, device number 3",
        "Oct 27 notatime host01 kernel: x",
        "Oct 27 14:32:01 host01 only",
        "kernel:",
        "error: Failed password for root from <ip4:1> port 22 ssh2",
        "error: authorized_keys changed for bob",
        "a=b: Failed password for root",
        "pid=1 comm=x uuid=y: Held x",
        "warning: x y",
        "key=value no end",
        "2023-10-27TXX host kernel: x",
    ] {
        assert_eq!(logprefix::strip(line), None, "{line:?}");
    }
}

/// An app's own `error: <text>` line never becomes the start of a line, so
/// user-chosen text cannot reach an anchored template.
#[test]
fn an_app_prefix_does_not_expose_anchored_templates() {
    let mut burst = ev(
        Source::Journal,
        "error: Failed password for root from <ip4:1> port 22 ssh2",
    );
    burst.count = 20;
    assert!(!fires("failed_login_burst", &burst));
    let mut real = ev(
        Source::Journal,
        "Failed password for root from <ip4:1> port 22 ssh2",
    );
    real.count = 20;
    assert!(fires("failed_login_burst", &real));
    assert!(!fires(
        "new_ssh_key",
        &ev(Source::App, "error: authorized_keys changed for bob")
    ));
    assert!(fires(
        "new_ssh_key",
        &ev(Source::App, "authorized_keys changed for bob")
    ));
    assert!(!fires(
        "ext4_errors",
        &ev(Source::Kmsg, "error: EXT4-fs error (device sdb1): x")
    ));
}

/// FT-1416: a respawn is a loop only on a repeat, in any wording of the exit line.
#[test]
fn respawn_exit_lines_loop_on_repeat_in_other_wording() {
    for msg in [
        "supervise-daemon: /usr/local/bin/pg-api, pid 442, exited with return code 3",
        "supervise-daemon: /usr/local/bin/pg-api, pid 442, exited with exit code 3",
        "supervise-daemon: /usr/local/bin/pg-api, pid 442, exited with status 3",
        "Dec 21 18:55:21 pg-ct daemon.warn supervise-daemon[441]: pg-api, pid 442, terminated with return code 3",
    ] {
        let mut e = ev(Source::Journal, msg);
        assert!(
            !fires("openrc_respawn_loop", &e),
            "one exit is a crash: {msg:?}"
        );
        e.count = 2;
        assert!(fires("openrc_respawn_loop", &e), "{msg:?}");
    }
    let mut e = ev(Source::Journal, "pg-api, pid 442, exited with exit code 3");
    e.count = 9;
    assert!(
        !fires("openrc_respawn_loop", &e),
        "not from supervise-daemon"
    );
}

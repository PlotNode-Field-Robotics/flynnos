//! The starter pack (design v2 section 4): about 60 playbooks, one TOML
//! file each under `playbooks/`, and the maintenance flows under
//! `maintenance/`, all embedded in the crate so every Tentacle, Kora and
//! the Proving Ground run the same pack.
//!
//! Every playbook starts in `warn` (a few that only record start in
//! `observe`). The two update playbooks (`reboot_needed`, `security_updates_waiting`)
//! only report (FT-1440): Kora never installs updates or reboots on her own. Flynn promotes a playbook to
//! `enforce`, one at a time, from the warn-mode scorecard.

use crate::Error;
use crate::maintenance::{self, Flow};
use crate::playbook::{self, Playbook};

/// The embedded playbook files, by file name.
pub const PLAYBOOK_FILES: &[(&str, &str)] = &[
    (
        "expected_missing.toml",
        include_str!("../playbooks/expected_missing.toml"),
    ),
    (
        "ha_supervisor_issue.toml",
        include_str!("../playbooks/ha_supervisor_issue.toml"),
    ),
    (
        "ha_update_waiting.toml",
        include_str!("../playbooks/ha_update_waiting.toml"),
    ),
    (
        "alpine_repo_unreachable.toml",
        include_str!("../playbooks/alpine_repo_unreachable.toml"),
    ),
    (
        "alpine_pkg_missing.toml",
        include_str!("../playbooks/alpine_pkg_missing.toml"),
    ),
    (
        "apk_untrusted_key.toml",
        include_str!("../playbooks/apk_untrusted_key.toml"),
    ),
    (
        "openrc_respawn_loop.toml",
        include_str!("../playbooks/openrc_respawn_loop.toml"),
    ),
    (
        "openrc_service_crashed.toml",
        include_str!("../playbooks/openrc_service_crashed.toml"),
    ),
    (
        "pacman_db_locked.toml",
        include_str!("../playbooks/pacman_db_locked.toml"),
    ),
    (
        "pacman_keyring_error.toml",
        include_str!("../playbooks/pacman_keyring_error.toml"),
    ),
    (
        "pacman_mirror_unreachable.toml",
        include_str!("../playbooks/pacman_mirror_unreachable.toml"),
    ),
    (
        "sudo_denied.toml",
        include_str!("../playbooks/sudo_denied.toml"),
    ),
    (
        "service_order_cycle.toml",
        include_str!("../playbooks/service_order_cycle.toml"),
    ),
    (
        "conflicting_packages.toml",
        include_str!("../playbooks/conflicting_packages.toml"),
    ),
    (
        "held_package_block.toml",
        include_str!("../playbooks/held_package_block.toml"),
    ),
    (
        "clock_jump.toml",
        include_str!("../playbooks/clock_jump.toml"),
    ),
    (
        "apt_sources_broken.toml",
        include_str!("../playbooks/apt_sources_broken.toml"),
    ),
    (
        "backup_silent.toml",
        include_str!("../playbooks/backup_silent.toml"),
    ),
    (
        "clock_drift.toml",
        include_str!("../playbooks/clock_drift.toml"),
    ),
    (
        "updates_check_broken.toml",
        include_str!("../playbooks/updates_check_broken.toml"),
    ),
    (
        "smart_unreadable.toml",
        include_str!("../playbooks/smart_unreadable.toml"),
    ),
    (
        "collector_stalled.toml",
        include_str!("../playbooks/collector_stalled.toml"),
    ),
    (
        "container_died.toml",
        include_str!("../playbooks/container_died.toml"),
    ),
    (
        "container_unhealthy.toml",
        include_str!("../playbooks/container_unhealthy.toml"),
    ),
    (
        "disk_full.toml",
        include_str!("../playbooks/disk_full.toml"),
    ),
    (
        "disk_filling_trend.toml",
        include_str!("../playbooks/disk_filling_trend.toml"),
    ),
    (
        "disk_io_errors.toml",
        include_str!("../playbooks/disk_io_errors.toml"),
    ),
    (
        "dns_failing.toml",
        include_str!("../playbooks/dns_failing.toml"),
    ),
    (
        "dpkg_interrupted.toml",
        include_str!("../playbooks/dpkg_interrupted.toml"),
    ),
    (
        "ext4_errors.toml",
        include_str!("../playbooks/ext4_errors.toml"),
    ),
    (
        "failed_login_burst.toml",
        include_str!("../playbooks/failed_login_burst.toml"),
    ),
    (
        "fs_readonly.toml",
        include_str!("../playbooks/fs_readonly.toml"),
    ),
    (
        "heartbeat_missing.toml",
        include_str!("../playbooks/heartbeat_missing.toml"),
    ),
    (
        "held_packages.toml",
        include_str!("../playbooks/held_packages.toml"),
    ),
    (
        "jellyfin_down.toml",
        include_str!("../playbooks/jellyfin_down.toml"),
    ),
    (
        "kvmd_down.toml",
        include_str!("../playbooks/kvmd_down.toml"),
    ),
    (
        "link_flapping.toml",
        include_str!("../playbooks/link_flapping.toml"),
    ),
    (
        "login_new_network.toml",
        include_str!("../playbooks/login_new_network.toml"),
    ),
    (
        "mac_battery_service.toml",
        include_str!("../playbooks/mac_battery_service.toml"),
    ),
    (
        "mac_kernel_panic.toml",
        include_str!("../playbooks/mac_kernel_panic.toml"),
    ),
    (
        "mac_launchd_crash_loop.toml",
        include_str!("../playbooks/mac_launchd_crash_loop.toml"),
    ),
    (
        "mac_posture_off.toml",
        include_str!("../playbooks/mac_posture_off.toml"),
    ),
    (
        "mac_smart_failing.toml",
        include_str!("../playbooks/mac_smart_failing.toml"),
    ),
    (
        "mac_updates_waiting.toml",
        include_str!("../playbooks/mac_updates_waiting.toml"),
    ),
    ("mce_edac.toml", include_str!("../playbooks/mce_edac.toml")),
    (
        "mce_hardware_error.toml",
        include_str!("../playbooks/mce_hardware_error.toml"),
    ),
    (
        "media_maintenance.toml",
        include_str!("../playbooks/media_maintenance.toml"),
    ),
    (
        "memory_leak_trend.toml",
        include_str!("../playbooks/memory_leak_trend.toml"),
    ),
    (
        "memory_short.toml",
        include_str!("../playbooks/memory_short.toml"),
    ),
    (
        "timers_unread.toml",
        include_str!("../playbooks/timers_unread.toml"),
    ),
    (
        "mmc_errors.toml",
        include_str!("../playbooks/mmc_errors.toml"),
    ),
    (
        "msd_filling.toml",
        include_str!("../playbooks/msd_filling.toml"),
    ),
    (
        "mount_missing.toml",
        include_str!("../playbooks/mount_missing.toml"),
    ),
    (
        "new_ssh_key.toml",
        include_str!("../playbooks/new_ssh_key.toml"),
    ),
    (
        "new_sudo_user.toml",
        include_str!("../playbooks/new_sudo_user.toml"),
    ),
    (
        "new_template.toml",
        include_str!("../playbooks/new_template.toml"),
    ),
    ("oom_kill.toml", include_str!("../playbooks/oom_kill.toml")),
    (
        "pi_throttled.toml",
        include_str!("../playbooks/pi_throttled.toml"),
    ),
    (
        "pi_undervoltage.toml",
        include_str!("../playbooks/pi_undervoltage.toml"),
    ),
    (
        "reboot_needed.toml",
        include_str!("../playbooks/reboot_needed.toml"),
    ),
    (
        "restart_loop.toml",
        include_str!("../playbooks/restart_loop.toml"),
    ),
    (
        "security_updates_waiting.toml",
        include_str!("../playbooks/security_updates_waiting.toml"),
    ),
    (
        "segfault_burst.toml",
        include_str!("../playbooks/segfault_burst.toml"),
    ),
    (
        "smart_worsening.toml",
        include_str!("../playbooks/smart_worsening.toml"),
    ),
    (
        "spool_near_full.toml",
        include_str!("../playbooks/spool_near_full.toml"),
    ),
    (
        "stream_stutter_io.toml",
        include_str!("../playbooks/stream_stutter_io.toml"),
    ),
    (
        "thermal_throttle.toml",
        include_str!("../playbooks/thermal_throttle.toml"),
    ),
    (
        "timer_missed.toml",
        include_str!("../playbooks/timer_missed.toml"),
    ),
    (
        "unit_failed.toml",
        include_str!("../playbooks/unit_failed.toml"),
    ),
    (
        "usb_drive_dropped.toml",
        include_str!("../playbooks/usb_drive_dropped.toml"),
    ),
    (
        "usb_reset.toml",
        include_str!("../playbooks/usb_reset.toml"),
    ),
    (
        "version_skew.toml",
        include_str!("../playbooks/version_skew.toml"),
    ),
    (
        "vpn_down_qbittorrent.toml",
        include_str!("../playbooks/vpn_down_qbittorrent.toml"),
    ),
];

/// The embedded maintenance flow files, by file name.
pub const FLOW_FILES: &[(&str, &str)] = &[(
    "nuc_media.toml",
    include_str!("../maintenance/nuc_media.toml"),
)];

/// Load every starter playbook, in file order. Fails if any file is bad or
/// two files define the same id (a test keeps both from happening).
pub fn playbooks() -> Result<Vec<Playbook>, Error> {
    let mut out: Vec<Playbook> = Vec::new();
    for (name, text) in PLAYBOOK_FILES {
        let pbs = playbook::parse(text)
            .map_err(|e| Error::new(format!("{name}: {}", e.context), e.message))?;
        for pb in pbs {
            if out.iter().any(|p| p.id == pb.id) {
                return Err(Error::new(
                    *name,
                    format!("playbook {} is defined twice", pb.id),
                ));
            }
            out.push(pb);
        }
    }
    Ok(out)
}

/// Load every starter maintenance flow.
pub fn flows() -> Result<Vec<Flow>, Error> {
    let mut out = Vec::new();
    for (name, text) in FLOW_FILES {
        out.extend(
            maintenance::parse(text)
                .map_err(|e| Error::new(format!("{name}: {}", e.context), e.message))?,
        );
    }
    Ok(out)
}

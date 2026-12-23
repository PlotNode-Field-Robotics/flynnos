//! What may run, in one place (FT-1371). Kora's planner and the root helper
//! on each device (`tentacle-act`) both read these lists, so a plan cannot
//! promise what the helper refuses. The helper still checks every argument
//! itself; these lists only say which names exist.

use crate::wire::Step;

/// Every verb the root helper runs.
pub const HELPER_VERBS: &[&str] = &[
    "restart_unit",
    "start_unit",
    "stop_unit",
    "reset_failed_unit",
    "restart_container",
    "start_container",
    "stop_container",
    "pause",
    "mount",
    "wait_for_device",
    "dpkg_configure",
    "apt_simulate",
    "time_sync",
    "verify",
];

/// Every check the helper's `verify` runs.
pub const HELPER_CHECKS: &[&str] = &[
    "mount_present",
    "mount_missing",
    "unit_active",
    "container_running",
    "container_stopped",
    "container_healthy",
];

/// Steps Kora does herself and never sends to a helper.
const KORA_VERBS: &[&str] = &["record", "alert", "ticket"];

/// Unit name prefixes no plan and no order may restart, start, stop, reset or
/// pause, whatever a playbook or a config says. `kvmd` (FT-829): restarting
/// or stopping kvmd-otg drops the USB keyboard, mouse and drive of the machine
/// a PiKVM controls.
pub const NEVER_TOUCH_UNITS: &[&str] = &[
    "sshd",
    "ssh.",
    "ssh@",
    "tentacle",
    "systemd-",
    "dbus",
    "init.",
    "kvmd",
    // FT-1443: the power targets. Starting or restarting one reboots, halts
    // or powers off the machine. (`systemd-reboot`, `-poweroff`, `-halt`,
    // `-kexec` and the rest are already covered by `systemd-`.)
    "reboot.",
    "poweroff.",
    "halt.",
    "kexec.",
    "ctrl-alt-del.",
    "soft-reboot.",
    // Their old runlevel aliases, and everything else that takes the box
    // down or off the network: shutdown, rescue, emergency and sleep.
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
];

/// The device role of a PiKVM.
pub const PIKVM_ROLE: &str = "pikvm";

/// Verbs never run on a PiKVM (FT-830): each can drop the USB keyboard, mouse
/// and drive of the computer it controls.
pub const PIKVM_UNSAFE_VERBS: &[&str] = &["reboot", "reboot_if_needed", "apt_upgrade"];

/// Is this unit on the never-touch list? By name only: the helper also asks
/// systemd for the unit's other names (`Alias=`).
pub fn unit_never_touched(unit: &str) -> bool {
    NEVER_TOUCH_UNITS.iter().any(|p| unit.starts_with(p))
}

/// Could this step change anything? A check or a note cannot.
pub fn step_changes(verb: &str) -> bool {
    verb != "verify" && !KORA_VERBS.contains(&verb)
}

/// Can this step run: is it Kora's own, or one the helper knows? Arguments
/// are not judged here.
pub fn step_can_run(step: &Step) -> bool {
    let v = step.verb.as_str();
    if KORA_VERBS.contains(&v) {
        return true;
    }
    if v == "verify" {
        return step
            .args
            .first()
            .is_some_and(|c| HELPER_CHECKS.contains(&c.as_str()));
    }
    HELPER_VERBS.contains(&v)
}

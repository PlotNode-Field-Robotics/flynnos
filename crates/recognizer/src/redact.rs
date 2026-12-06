//! What may leave the box. Interface and unit names can carry identifiers
//! (a USB adapter's MAC in `enx…`, a disk serial or a user's name in a
//! mount or device unit), so every name is reduced to a safe form before it
//! is stored in a snapshot, whatever the source.

/// Interface name prefixes that are kernel or predictable names without an
/// identifier in them (`eth0`, `wlan0`, `end0`, `enp1s0`, `wlp2s0`, ...).
const IF_PREFIXES: [&str; 12] = [
    "eth", "wlan", "usb", "end", "eno", "ens", "enp", "wlp", "wls", "wwan", "wwp", "ib",
];

/// A network interface name that is safe to show.
///
/// - `enx<MAC>` / `wlx<MAC>` (USB adapters named by MAC) become
///   `eth (usb)` / `wlan (usb)`.
/// - A known prefix followed by lowercase letters and digits only, at most
///   15 characters (the kernel limit), is kept.
/// - Anything else becomes `other`.
pub fn ifname(name: &str) -> String {
    if name.starts_with("enx") {
        return "eth (usb)".into();
    }
    if name.starts_with("wlx") {
        return "wlan (usb)".into();
    }
    let plain = name.len() <= 15
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit());
    if plain && IF_PREFIXES.iter().any(|p| name.starts_with(p)) {
        name.into()
    } else {
        "other".into()
    }
}

/// systemd unit types.
const UNIT_TYPES: [&str; 11] = [
    "service",
    "socket",
    "device",
    "mount",
    "automount",
    "swap",
    "target",
    "path",
    "timer",
    "slice",
    "scope",
];

/// Unit types whose names are derived from paths and devices (a user's home,
/// a disk label or serial): only the type is kept.
const PATH_TYPES: [&str; 4] = ["mount", "automount", "device", "swap"];

/// A failed unit's name that is safe to show.
///
/// - Mount, automount, device and swap units become `*.<type>`.
/// - Template instances keep the template: `systemd-fsck@<anything>.service`
///   becomes `systemd-fsck@.service`.
/// - Other names with an escape (`\x2d`) become `*.<type>`.
/// - An unknown type becomes `unknown`.
pub fn unit(name: &str) -> String {
    let Some((stem, ty)) = name.rsplit_once('.') else {
        return "unknown".into();
    };
    if !UNIT_TYPES.contains(&ty) {
        return "unknown".into();
    }
    if PATH_TYPES.contains(&ty) {
        return format!("*.{ty}");
    }
    if let Some((template, _)) = stem.split_once('@') {
        return format!("{template}@.{ty}");
    }
    if stem.contains('\\') || stem.is_empty() {
        return format!("*.{ty}");
    }
    name.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interface_names() {
        assert_eq!(ifname("enx0a1b2c3d4e5f"), "eth (usb)");
        assert_eq!(ifname("wlx0a1b2c3d4e5f"), "wlan (usb)");
        for keep in [
            "eth0", "wlan0", "end0", "enp1s0", "wlp2s0", "eno1", "usb0", "wwan0",
        ] {
            assert_eq!(ifname(keep), keep);
        }
        for other in [
            "mynet",
            "eth0.100",
            "ETH0",
            "enp1s0-longer-than-15",
            "",
            "tailscale0",
        ] {
            assert_eq!(ifname(other), "other", "{other}");
        }
    }

    #[test]
    fn unit_names() {
        assert_eq!(unit("media-alice-USBSTICK.mount"), "*.mount");
        assert_eq!(
            unit(r"systemd-fsck@dev-disk-by\x2duuid-0000aaaa\x2d1111.service"),
            "systemd-fsck@.service"
        );
        assert_eq!(
            unit(r"dev-disk-by\x2did-usb\x2dSampleVendor_Stick_SERIAL0000\x2d0:0.device"),
            "*.device"
        );
        assert_eq!(unit("swapfile.swap"), "*.swap");
        assert_eq!(unit("home.automount"), "*.automount");
        assert_eq!(unit("backup.service"), "backup.service");
        assert_eq!(unit("getty@tty1.service"), "getty@.service");
        assert_eq!(unit(r"odd\x2dname.service"), "*.service");
        assert_eq!(unit("noext"), "unknown");
        assert_eq!(unit("thing.weird"), "unknown");
    }
}

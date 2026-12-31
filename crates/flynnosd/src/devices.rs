//! The device hub of this box: the plugins GRID registers and the `[[device]]`
//! sections that use them (docs/design/devices.md). Plugins register here,
//! once, at start, like the item plugins.

use crate::config::Config;
use crate::store::SECRETS_DIR;
use flynnos_devices::arcade::{Arcade, HealthFn, SystemLocal};
use flynnos_devices::secrets::SecretStore;
use flynnos_devices::{DevicePlugin, Hub};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Where the box keeps what must never leave it, under `<data>/secrets/`.
pub struct SecretPaths {
    pub root: PathBuf,
    /// The secret values (`<name>.secret.json`).
    pub values: PathBuf,
}

pub fn secret_paths(data: &Path) -> SecretPaths {
    let root = data.join(SECRETS_DIR);
    SecretPaths {
        values: root.join("values"),
        root,
    }
}

/// The plugin of the removed certificate path (FT-1723). A `[[device]]` that
/// still names it is left out with a warning, never a refused start. Its host
/// still counts for the health checks and [`allowed_addresses`].
const RETIRED_PLUGIN: &str = "linux-host";

/// The addresses the unit must let the service reach: `[ssh].allow_addresses`,
/// and the host of every device door, as an IP when it is one and resolved
/// now (at install, as root) when it is a name. A name that does not resolve
/// is warned about: list its address in `[ssh].allow_addresses`.
pub fn allowed_addresses(config: &Config) -> Vec<String> {
    let mut out: Vec<String> = config.ssh.allow_addresses.clone();
    // the hosted explain line (Kora, FT-1144) calls out only when it is on
    if config.kora.explain {
        out.extend(config.kora.explain_allow_addresses.iter().cloned());
    }
    for d in &config.devices {
        let mut hosts: Vec<(String, u16)> = Vec::new();
        if let Some(s) = &d.ssh {
            hosts.push((s.host.clone(), s.port));
        }
        if let Some(url) = d.native.as_ref().and_then(|n| n.url.as_deref()) {
            let (https, rest) = match url.strip_prefix("https://") {
                Some(r) => (true, r),
                None => (false, url.strip_prefix("http://").unwrap_or(url)),
            };
            let auth = rest.split(['/', '?', '#']).next().unwrap_or("");
            let (h, p) = match auth.rsplit_once(':') {
                Some((h, p)) if p.parse::<u16>().is_ok() && !auth.ends_with(']') => {
                    (h, p.parse().unwrap_or(80))
                }
                _ => (auth, if https { 443 } else { 80 }),
            };
            hosts.push((h.trim_matches(['[', ']']).to_owned(), p));
        }
        for (h, port) in hosts {
            if h.parse::<std::net::IpAddr>().is_ok() {
                out.push(h);
                continue;
            }
            use std::net::ToSocketAddrs;
            match (h.as_str(), port).to_socket_addrs() {
                Ok(it) => out.extend(it.map(|a| a.ip().to_string())),
                Err(e) => eprintln!(
                    "WARNING: device {}: cannot resolve {h} ({e}); add its address to [ssh].allow_addresses or the unit will block it",
                    d.id
                ),
            }
        }
    }
    out.sort();
    out.dedup();
    out
}

/// The device plugins this build has. Each later build step adds its own.
/// `arcade` (the narrow tools for this box, FT-190) needs nothing but
/// `health`, the service's own `/health` body.
fn plugins(config: &Config, health: &HealthFn) -> Vec<Arc<dyn DevicePlugin>> {
    let mut v: Vec<Arc<dyn DevicePlugin>> = Vec::new();
    if config
        .devices
        .iter()
        .any(|d| d.plugin == flynnos_devices::arcade::KIND)
    {
        v.push(Arc::new(Arcade::new(
            Arc::new(SystemLocal),
            Arc::clone(health),
            std::env::current_exe().ok(),
        )));
    }
    v
}

/// A health source for a hub built outside the running service (`flynnos
/// apply`'s dry start): it says so instead of reporting a health.
pub fn no_health() -> HealthFn {
    Arc::new(|| serde_json::json!({"status": "not running"}))
}

/// Build the hub from the config: `None` when no `[[device]]` is set. A
/// device naming a plugin this build does not have stops the start.
pub fn build(config: &Config, data: &Path) -> Result<Option<Arc<Hub>>, String> {
    build_with(config, data, &no_health())
}

/// How often the service looks at which devices answer, in seconds.
pub const LOOK_EVERY_S: u64 = 120;
const _: () = assert!(flynnos_devices::reach::STALE_LOOK_MS == 3 * LOOK_EVERY_S as i64 * 1000);

/// The key and the known hosts of the `device` tool, under
/// `<data>/secrets/ssh`. The key is made here on the first start. Without it
/// the service runs on and the tool says it can't reach devices.
pub fn open_reach(data: &Path, at_once: usize) -> Option<Arc<flynnos_devices::reach::Reach>> {
    let paths = secret_paths(data);
    let made = flynnos_devices::reach::Reach::open(&paths.root.join("ssh")).and_then(|r| {
        let secrets = SecretStore::open(paths.values).map_err(|e| e.to_string())?;
        Ok(Arc::new(
            r.with_secrets(Arc::new(secrets)).with_at_once(at_once),
        ))
    });
    made.inspect_err(|e| crate::logging::warn("devices cannot be reached", &[("reason", e)]))
        .ok()
}

/// Home Assistant's key for the `home_assistant` tool (FT-67): a file that
/// holds only a long-lived token of an administrator there, owned by the
/// service user and closed to everyone else. It is read at each call.
pub fn ha_key(data: &Path) -> PathBuf {
    secret_paths(data).root.join("ha-token")
}

/// [`build`], with the running service's health for `arcade.deploy.status`.
pub fn build_with(
    config: &Config,
    data: &Path,
    health: &HealthFn,
) -> Result<Option<Arc<Hub>>, String> {
    let (retired, devices): (Vec<_>, Vec<_>) = config
        .devices
        .iter()
        .cloned()
        .partition(|d| d.plugin == RETIRED_PLUGIN);
    if !retired.is_empty() {
        let ids: Vec<&str> = retired.iter().map(|d| d.id.as_str()).collect();
        crate::logging::warn(
            "linux-host devices are ignored: that plugin was removed, the device tool reaches machines now",
            &[("devices", &ids.join(", "))],
        );
    }
    if devices.is_empty() {
        return Ok(None);
    }
    let secrets = SecretStore::open(secret_paths(data).values).map_err(|e| e.to_string())?;
    Hub::new(plugins(config, health), devices, Arc::new(secrets))
        .map(|h| {
            Some(Arc::new(h.persist_rates(
                secret_paths(data).root.join("device-rates.json"),
            )))
        })
        .map_err(|e| format!("the device hub did not start: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_unit_is_told_the_device_addresses() {
        let c = Config::parse(
            "[ssh]\nallow_addresses = [\"10.1.0.0/24\"]\n[[device]]\nid=\"a\"\nplugin=\"linux-host\"\n[device.ssh]\nhost=\"192.168.1.20\"\n[[device]]\nid=\"b\"\nplugin=\"fake\"\n[device.native]\nurl=\"http://127.0.0.1:8123/x\"",
        )
        .unwrap();
        assert_eq!(
            allowed_addresses(&c),
            vec!["10.1.0.0/24", "127.0.0.1", "192.168.1.20"]
        );
        assert!(Config::parse("[ssh]\nallow_addresses = [\"a b\"]").is_err());
    }

    const EXPLAIN: &str = "[kora]\nenabled = true\nexplain_token_file = \"/etc/t\"\nexplain_allow_addresses = [\"203.0.113.0/24\", \"2001:db8::/32\"]\n";

    #[test]
    fn explain_addresses_are_added_only_when_explain_is_on() {
        // listed but explain off: the unit is as it was
        let off = Config::parse(EXPLAIN).unwrap();
        assert!(allowed_addresses(&off).is_empty());
        // explain on with no list: as it was
        let none = Config::parse(
            "[kora]\nenabled = true\nexplain = true\nexplain_token_file = \"/etc/t\"\n",
        )
        .unwrap();
        assert!(allowed_addresses(&none).is_empty());
        // on with a list: the CIDRs are added
        let on = Config::parse(&format!("{EXPLAIN}explain = true\n")).unwrap();
        assert_eq!(
            allowed_addresses(&on),
            vec!["2001:db8::/32", "203.0.113.0/24"]
        );
    }

    #[test]
    fn a_bad_explain_address_is_refused_by_the_config() {
        let bad = "[kora]\nenabled = true\nexplain = true\nexplain_token_file = \"/etc/t\"\nexplain_allow_addresses = [\"203.0.113.0/99\"]\n";
        assert!(Config::parse(bad).is_err());
    }

    #[test]
    fn no_devices_means_no_hub() {
        assert!(
            build(&Config::default(), Path::new("/nonexistent"))
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn a_device_with_no_such_plugin_stops_the_start() {
        let c = Config::parse("[[device]]\nid=\"a\"\nplugin=\"nope\"").unwrap();
        let d = crate::store::testutil::tmpdir("dev-noplugin");
        let e = build(&c, &d).err().unwrap();
        assert!(e.contains("no plugin named"), "{e}");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn an_old_linux_host_device_is_left_out_and_the_start_goes_on() {
        let d = crate::store::testutil::tmpdir("dev-retired");
        let old = "[ssh]\nsource_address=\"192.0.2.10\"\n[[device]]\nid=\"nuc\"\nplugin=\"linux-host\"\n[device.ssh]\nhost=\"192.0.2.20\"\n";
        let c = Config::parse(old).unwrap();
        assert!(build(&c, &d).unwrap().is_none());
        // its address stays open for the health checks
        assert_eq!(allowed_addresses(&c), vec!["192.0.2.20"]);
        // the devices beside it are still served
        let c = Config::parse(&format!(
            "{old}[[device]]\nid=\"arcade\"\nplugin=\"arcade\""
        ))
        .unwrap();
        let hub = build(&c, &d).unwrap().unwrap();
        assert_eq!(hub.device_ids().collect::<Vec<_>>(), ["arcade"]);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn the_arcade_device_settings_are_checked() {
        let d = crate::store::testutil::tmpdir("dev-arcade");
        let c = Config::parse(
            "[[device]]\nid=\"arcade\"\nplugin=\"arcade\"\n[device.arcade]\nunits=[\"flynnosd.service\"]",
        )
        .unwrap();
        let hub = build(&c, &d).unwrap().unwrap();
        let ops = hub.read("@device/arcade/ops").unwrap();
        assert_eq!(ops["count"], 4);
        assert_eq!(
            hub.read("@devices").unwrap()["devices"][0]["doors"][0],
            "local"
        );
        // a wrong key or a door stops the start, as `flynnos apply` checks
        let bad = Config::parse(
            "[[device]]\nid=\"arcade\"\nplugin=\"arcade\"\n[device.arcade]\nunits=[\"a;b.service\"]",
        )
        .unwrap();
        assert!(build(&bad, &d).err().unwrap().contains("units"));
        let bad = Config::parse(
            "[[device]]\nid=\"arcade\"\nplugin=\"arcade\"\n[device.ssh]\nhost=\"h.example\"",
        )
        .unwrap();
        assert!(build(&bad, &d).err().unwrap().contains("this box only"));
        // one arcade device per box
        let two = Config::parse(
            "[[device]]\nid=\"arcade\"\nplugin=\"arcade\"\n[[device]]\nid=\"box2\"\nplugin=\"arcade\"",
        )
        .unwrap();
        assert!(build(&two, &d).err().unwrap().contains("only one"));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn the_log_tool_reads_the_namespace_the_units_log_into() {
        assert_eq!(
            flynnos_devices::arcade::JOURNAL_NAMESPACE,
            flynnos_platform::service::LOG_NAMESPACE
        );
        // (flynnos-platform's own test checks the unit carries the line)
    }

    #[test]
    fn the_arcade_settings_keys_are_the_documented_ones() {
        let documented: Vec<&str> = crate::gem::KEYS
            .iter()
            .filter_map(|(k, _)| k.strip_prefix("device[].arcade."))
            .collect();
        assert_eq!(documented, flynnos_devices::arcade::SETTINGS_KEYS);
    }

    #[test]
    fn device_sections_are_checked_by_the_config() {
        let e = Config::parse("[[device]]\nid=\"a\"\nplugin=\"p\"\nsecret=1").unwrap_err();
        assert!(e.to_string().contains("device[0].secret"), "{e}");
        let c = Config::parse("[[device]]\nid=\"a\"\nplugin=\"p\"").unwrap();
        assert_eq!(c.devices.len(), 1);
    }
}

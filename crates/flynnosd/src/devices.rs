//! The device hub of this box: the plugins GRID registers and the `[[device]]`
//! sections that use them (docs/design/devices.md). Plugins register here,
//! once, at start, like the item plugins.

use crate::config::Config;
use crate::store::SECRETS_DIR;
use flynnos_devices::arcade::{Arcade, HealthFn, SystemLocal};
use flynnos_devices::ca::{Ca, CaKey, CertCache, CertPolicy, SystemRunner};
use flynnos_devices::linux_host::LinuxHost;
use flynnos_devices::secrets::SecretStore;
use flynnos_devices::ssh::SystemSsh;
use flynnos_devices::{DevicePlugin, Hub};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Where the box keeps what must never leave it, under `<data>/secrets/`.
pub struct SecretPaths {
    pub root: PathBuf,
    /// The secret values (`<name>.secret.json`).
    pub values: PathBuf,
    /// The SSH CA key (`ca`, `ca.pub`) and its serial counter.
    pub ca: PathBuf,
}

pub fn secret_paths(data: &Path) -> SecretPaths {
    let root = data.join(SECRETS_DIR);
    SecretPaths {
        values: root.join("values"),
        ca: root.join("ca"),
        root,
    }
}

const DEFAULT_OPS: &str = "/usr/local/bin/flynnos-run ops";
const DEFAULT_LOGS: &str = "/usr/local/bin/flynnos-run logs";

/// Why the CA cannot be opened, so the caller can tell "not set up yet"
/// (a warning: the box still starts) from a setting that is wrong (an error).
pub enum CaProblem {
    NotSetUp(String),
    Wrong(String),
}

impl std::fmt::Display for CaProblem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (CaProblem::NotSetUp(m) | CaProblem::Wrong(m)) = self;
        f.write_str(m)
    }
}

/// The SSH CA signer, from the key `flynnosd ca init` made.
pub fn open_ca(config: &Config, data: &Path) -> Result<Ca, CaProblem> {
    let paths = secret_paths(data);
    let key = paths.ca.join("ca");
    if !key.exists() {
        return Err(CaProblem::NotSetUp(format!(
            "no SSH CA key at {}: run `flynnosd ca init`",
            key.display()
        )));
    }
    let source = config.ssh.source_address.clone().ok_or_else(|| {
        CaProblem::NotSetUp(
            "set `source_address` in [ssh] (this box's address as devices see it): it goes into every cert"
                .into(),
        )
    })?;
    flynnos_devices::ca::check_tools().map_err(|e| CaProblem::NotSetUp(e.to_string()))?;
    let run = ssh_run_dir(config, data).map_err(CaProblem::Wrong)?;
    Ca::open(
        CaKey::File(key),
        &paths.ca,
        &run,
        CertPolicy {
            source_address: source,
            ops_command: config
                .ssh
                .ops_command
                .clone()
                .unwrap_or_else(|| DEFAULT_OPS.into()),
            logs_command: config
                .ssh
                .logs_command
                .clone()
                .unwrap_or_else(|| DEFAULT_LOGS.into()),
        },
        Arc::new(SystemRunner),
        None,
    )
    .map_err(|e| CaProblem::Wrong(e.to_string()))
}

/// The real path of `p`, even when its last parts do not exist yet: the
/// nearest existing ancestor is canonicalized and the rest appended (with
/// `.` and `..` folded).
fn canon_lossy(p: &Path) -> PathBuf {
    let mut abs = if p.is_absolute() {
        PathBuf::new()
    } else {
        std::env::current_dir().unwrap_or_default()
    };
    for c in p.components() {
        match c {
            std::path::Component::ParentDir => {
                abs.pop();
            }
            std::path::Component::CurDir => {}
            other => abs.push(other),
        }
    }
    let mut tail = Vec::new();
    let mut base = abs.clone();
    loop {
        if let Ok(r) = base.canonicalize() {
            return tail
                .iter()
                .rev()
                .fold(r, |a, c: &std::ffi::OsString| a.join(c));
        }
        match (base.file_name().map(|n| n.to_owned()), base.parent()) {
            (Some(n), Some(par)) => {
                tail.push(n);
                base = par.to_owned();
            }
            _ => return abs,
        }
    }
}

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

/// Where connection sockets go: `[ssh].run_dir`, else `/run/flynnos` (give
/// the unit `RuntimeDirectory=flynnos`). Never inside the data dir except
/// under `secrets/`: the rest of the data dir is exported.
pub fn ssh_run_dir(config: &Config, data: &Path) -> Result<PathBuf, String> {
    let dir = config
        .ssh
        .run_dir
        .clone()
        .unwrap_or_else(|| PathBuf::from("/run/flynnos"));
    // compare real paths: `..`, symlinks and a relative data dir must not
    // get a run_dir past the check
    let (real_dir, real_data) = (canon_lossy(&dir), canon_lossy(data));
    if real_dir.starts_with(&real_data) && !real_dir.starts_with(real_data.join(SECRETS_DIR)) {
        return Err(format!(
            "[ssh].run_dir {} is inside the data dir, which is exported; use a place outside it, or under {}",
            dir.display(),
            secret_paths(data).root.display()
        ));
    }
    Ok(dir)
}

/// The plugins registered, and the names of those left off.
pub type Plugins = (Vec<Arc<dyn DevicePlugin>>, Vec<&'static str>);

/// The device plugins this build has, and the plugin names left out because
/// they are not set up. Each later build step adds its own (Home Assistant,
/// Solar Assistant, the S.A.W.). `linux-host` needs the CA: without one it is
/// off, with a warning, and the box still starts. `arcade` (the narrow tools
/// for this box, FT-190) needs nothing but `health`, the service's own
/// `/health` body.
pub fn plugins(config: &Config, data: &Path, health: &HealthFn) -> Result<Plugins, String> {
    let mut v: Vec<Arc<dyn DevicePlugin>> = Vec::new();
    let mut off = Vec::new();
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
    if config.devices.iter().any(|d| d.plugin == "linux-host") {
        match open_ca(config, data) {
            Ok(ca) => {
                let known_hosts = config
                    .ssh
                    .known_hosts
                    .clone()
                    .unwrap_or_else(|| secret_paths(data).root.join("known_hosts"));
                let host = LinuxHost::new(
                    Arc::new(CertCache::new(ca)),
                    Arc::new(SystemSsh::new()?),
                    known_hosts,
                    ssh_run_dir(config, data)?,
                )?;
                v.push(Arc::new(host));
            }
            Err(CaProblem::NotSetUp(why)) => {
                crate::logging::warn(
                    "linux-host is off: its devices are not served",
                    &[("reason", &why)],
                );
                off.push("linux-host");
            }
            Err(CaProblem::Wrong(why)) => return Err(why),
        }
    }
    Ok((v, off))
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

/// The key and the known hosts of the `device` tool, under
/// `<data>/secrets/ssh`. The key is made here on the first start. Without it
/// the service runs on and the tool says it can't reach devices.
pub fn open_reach(data: &Path) -> Option<Arc<flynnos_devices::reach::Reach>> {
    let paths = secret_paths(data);
    let made = flynnos_devices::reach::Reach::open(&paths.root.join("ssh")).and_then(|r| {
        let secrets = SecretStore::open(paths.values).map_err(|e| e.to_string())?;
        Ok(Arc::new(r.with_secrets(Arc::new(secrets))))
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
    if config.devices.is_empty() {
        return Ok(None);
    }
    let secrets = SecretStore::open(secret_paths(data).values).map_err(|e| e.to_string())?;
    let (plugins, off) = plugins(config, data, health)?;
    let devices: Vec<_> = config
        .devices
        .iter()
        .filter(|d| !off.contains(&d.plugin.as_str()))
        .cloned()
        .collect();
    if devices.is_empty() {
        return Ok(None);
    }
    Hub::new(plugins, devices, Arc::new(secrets))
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
    fn linux_host_is_off_with_a_warning_until_the_ca_is_set_up() {
        let d = crate::store::testutil::tmpdir("dev-lh");
        let c = Config::parse(
            "[[device]]\nid=\"nuc\"\nplugin=\"linux-host\"\n[device.ssh]\nhost=\"nuc.example\"",
        )
        .unwrap();
        // no CA: the box starts, with no hub for it
        assert!(build(&c, &d).unwrap().is_none());
        let paths = secret_paths(&d);
        Ca::init(&paths.ca, &SystemRunner).unwrap();
        // no source_address: still off
        assert!(build(&c, &d).unwrap().is_none());
        let mut c2 = c.clone();
        c2.ssh.source_address = Some("192.0.2.10".into());
        c2.ssh.run_dir = Some(secret_paths(&d).root.join("r"));
        let hub = build(&c2, &d).unwrap().unwrap();
        assert!(hub.read("@devices").is_some());
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_run_dir_inside_the_data_dir_is_refused_unless_under_secrets() {
        let d = crate::store::testutil::tmpdir("dev-rundir");
        let mut c = Config::parse(
            "[[device]]\nid=\"nuc\"\nplugin=\"linux-host\"\n[device.ssh]\nhost=\"nuc.example\"",
        )
        .unwrap();
        c.ssh.source_address = Some("192.0.2.10".into());
        Ca::init(&secret_paths(&d).ca, &SystemRunner).unwrap();
        c.ssh.run_dir = Some(d.join("sockets"));
        let e = build(&c, &d).err().unwrap();
        assert!(e.contains("inside the data dir"), "{e}");
        // `..` and a symlink do not get past it
        c.ssh.run_dir = Some(d.join("secrets").join("..").join("sockets"));
        assert!(build(&c, &d).err().unwrap().contains("inside the data dir"));
        let link = std::env::temp_dir().join(format!("flynnosd-rl-{}", std::process::id()));
        let _ = std::fs::remove_file(&link);
        std::os::unix::fs::symlink(&d, &link).unwrap();
        c.ssh.run_dir = Some(link.join("sockets"));
        assert!(build(&c, &d).err().unwrap().contains("inside the data dir"));
        std::fs::remove_file(&link).unwrap();
        assert!(
            ssh_run_dir(&Config::default(), &d)
                .unwrap()
                .starts_with("/run")
        );
        c.ssh.run_dir = Some(secret_paths(&d).root.join("run"));
        // (a long temp dir, as on macOS, then fails later for its own reason)
        assert!(ssh_run_dir(&c, &d).is_ok());
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn the_arcade_device_needs_no_ca_and_its_settings_are_checked() {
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

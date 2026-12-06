//! The device hub of this box: the plugins GRID registers and the `[[device]]`
//! sections that use them (docs/design/devices.md). Plugins register here,
//! once, at start, like the item plugins.

use crate::config::Config;
use crate::store::SECRETS_DIR;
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

/// Where connection sockets go: `[ssh].run_dir`, else `/run/flynnos` (give
/// the unit `RuntimeDirectory=flynnos`). Never inside the data dir except
/// under `secrets/`: the rest of the data dir is exported.
pub fn ssh_run_dir(config: &Config, data: &Path) -> Result<PathBuf, String> {
    let dir = config
        .ssh
        .run_dir
        .clone()
        .unwrap_or_else(|| PathBuf::from("/run/flynnos"));
    if dir.starts_with(data) && !dir.starts_with(secret_paths(data).root) {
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
/// off, with a warning, and the box still starts.
pub fn plugins(config: &Config, data: &Path) -> Result<Plugins, String> {
    let mut v: Vec<Arc<dyn DevicePlugin>> = Vec::new();
    let mut off = Vec::new();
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

/// Build the hub from the config: `None` when no `[[device]]` is set. A
/// device naming a plugin this build does not have stops the start.
pub fn build(config: &Config, data: &Path) -> Result<Option<Arc<Hub>>, String> {
    if config.devices.is_empty() {
        return Ok(None);
    }
    let secrets = SecretStore::open(secret_paths(data).values).map_err(|e| e.to_string())?;
    let (plugins, off) = plugins(config, data)?;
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
    fn device_sections_are_checked_by_the_config() {
        let e = Config::parse("[[device]]\nid=\"a\"\nplugin=\"p\"\nsecret=1").unwrap_err();
        assert!(e.to_string().contains("device[0].secret"), "{e}");
        let c = Config::parse("[[device]]\nid=\"a\"\nplugin=\"p\"").unwrap();
        assert_eq!(c.devices.len(), 1);
    }
}

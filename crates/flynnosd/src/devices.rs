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

/// The SSH CA signer, from the key `flynnosd ca init` made.
pub fn open_ca(config: &Config, data: &Path) -> Result<Ca, String> {
    let paths = secret_paths(data);
    let key = paths.ca.join("ca");
    if !key.exists() {
        return Err(format!(
            "no SSH CA key at {}: run `flynnosd ca init`",
            key.display()
        ));
    }
    let source = config.ssh.source_address.clone().ok_or(
        "set `source_address` in [ssh] (this box's address as devices see it): it goes into every cert",
    )?;
    let run = ssh_run_dir(config, data);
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
    .map_err(|e| e.to_string())
}

fn ssh_run_dir(config: &Config, data: &Path) -> PathBuf {
    config
        .ssh
        .run_dir
        .clone()
        .unwrap_or_else(|| secret_paths(data).root.join("run"))
}

/// The device plugins this build has. Each later build step adds its own
/// (Home Assistant, Solar Assistant, the S.A.W.). `linux-host` is there only
/// when a device uses it, because it needs the CA.
pub fn plugins(config: &Config, data: &Path) -> Result<Vec<Arc<dyn DevicePlugin>>, String> {
    let mut v: Vec<Arc<dyn DevicePlugin>> = Vec::new();
    if config.devices.iter().any(|d| d.plugin == "linux-host") {
        let ca = open_ca(config, data)?;
        let known_hosts = config
            .ssh
            .known_hosts
            .clone()
            .unwrap_or_else(|| secret_paths(data).root.join("known_hosts"));
        let host = LinuxHost::new(
            Arc::new(CertCache::new(ca)),
            Arc::new(SystemSsh),
            known_hosts,
            ssh_run_dir(config, data),
        )?;
        v.push(Arc::new(host));
    }
    Ok(v)
}

/// Build the hub from the config: `None` when no `[[device]]` is set. A
/// device naming a plugin this build does not have stops the start.
pub fn build(config: &Config, data: &Path) -> Result<Option<Arc<Hub>>, String> {
    if config.devices.is_empty() {
        return Ok(None);
    }
    let secrets = SecretStore::open(secret_paths(data).values).map_err(|e| e.to_string())?;
    Hub::new(
        plugins(config, data)?,
        config.devices.clone(),
        Arc::new(secrets),
    )
    .map(|h| Some(Arc::new(h)))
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
    fn linux_host_needs_the_ca_and_a_source_address() {
        let d = crate::store::testutil::tmpdir("dev-lh");
        let c = Config::parse(
            "[[device]]\nid=\"nuc\"\nplugin=\"linux-host\"\n[device.ssh]\nhost=\"nuc.example\"",
        )
        .unwrap();
        let e = build(&c, &d).err().unwrap();
        assert!(e.contains("flynnosd ca init"), "{e}");
        let paths = secret_paths(&d);
        Ca::init(&paths.ca, &SystemRunner).unwrap();
        let e = build(&c, &d).err().unwrap();
        assert!(e.contains("source_address"), "{e}");
        let mut c2 = c.clone();
        c2.ssh.source_address = Some("192.0.2.10".into());
        c2.ssh.run_dir = Some(d.join("r"));
        let hub = build(&c2, &d).unwrap().unwrap();
        assert!(hub.read("@devices").is_some());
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

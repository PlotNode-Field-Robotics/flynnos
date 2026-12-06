//! The device hub of this box: the plugins GRID registers and the `[[device]]`
//! sections that use them (docs/design/devices.md). Plugins register here,
//! once, at start, like the item plugins.

use crate::config::Config;
use flynnos_devices::{DevicePlugin, Hub, NoCredentials};
use std::path::Path;
use std::sync::Arc;

/// The device plugins this build has. Each later build step adds its own
/// (`linux-host`, then Home Assistant, Solar Assistant, the S.A.W.).
pub fn plugins() -> Vec<Arc<dyn DevicePlugin>> {
    Vec::new()
}

/// Build the hub from the config: `None` when no `[[device]]` is set. A
/// device naming a plugin this build does not have stops the start.
pub fn build(config: &Config, data: &Path) -> Result<Option<Arc<Hub>>, String> {
    if config.devices.is_empty() {
        return Ok(None);
    }
    Hub::new(plugins(), config.devices.clone(), Arc::new(NoCredentials))
        .map(|h| Some(Arc::new(h.persist_rates(data.join("devices-rates.json")))))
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
        let e = build(&c, Path::new("/nonexistent")).err().unwrap();
        assert!(e.contains("no plugin named"), "{e}");
    }

    #[test]
    fn device_sections_are_checked_by_the_config() {
        let e = Config::parse("[[device]]\nid=\"a\"\nplugin=\"p\"\nsecret=1").unwrap_err();
        assert!(e.to_string().contains("device[0].secret"), "{e}");
        let c = Config::parse("[[device]]\nid=\"a\"\nplugin=\"p\"").unwrap();
        assert_eq!(c.devices.len(), 1);
    }
}

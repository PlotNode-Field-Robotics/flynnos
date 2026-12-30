//! Kora's phone notices (FT-2014): the one Home Assistant service call the
//! server makes by itself, a companion app notification. The key goes only
//! to the device it is kept for (FT-1603), as for the `home_assistant` tool.

use crate::reach::ready_machines;
use flynnos_ha::{Ha, key_owner};
use flynnos_tron::Tron;
use serde_json::Value;
use std::path::Path;
use std::time::Duration;

const LIMIT: Duration = Duration::from_secs(20);

/// Call `service` (`notify.mobile_app_...`, nothing else) with `data`.
pub fn send<S: disc::Store>(
    tron: &Tron<S>,
    key: &Path,
    service: &str,
    data: &Value,
) -> Result<(), String>
where
    S::Error: std::fmt::Debug,
{
    let name = phone_name(service).ok_or("only a phone's notify service may be called")?;
    let id = key_owner(key)?.ok_or(
        "it is not yet known which device Home Assistant's key is for: use the home_assistant tool once",
    )?;
    let machine = tron
        .reader()
        .read(|v, _| ready_machines(v))
        .into_iter()
        .find(|m| m.id == id)
        .ok_or("Home Assistant's device is not ready on the list")?;
    let ha = Ha::open(&machine.addresses, key, LIMIT).map_err(|f| f.message)?;
    ha.rest(
        "POST",
        &format!("/api/services/notify/mobile_app_{name}"),
        Some(data),
    )
    .map(|_| ())
    .map_err(|f| f.message)
}

/// The phone's name in `notify.mobile_app_<name>`; nothing else passes.
fn phone_name(service: &str) -> Option<&str> {
    service.strip_prefix("notify.mobile_app_").filter(|n| {
        !n.is_empty()
            && n.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
    })
}

#[cfg(test)]
mod tests {
    use super::phone_name;

    #[test]
    fn only_a_phones_notify_service_passes() {
        assert_eq!(phone_name("notify.mobile_app_my_phone"), Some("my_phone"));
        for no in [
            "notify.mobile_app_",
            "notify.all",
            "light.turn_on",
            "notify.mobile_app_a/../../states",
            "notify.mobile_app_A",
        ] {
            assert_eq!(phone_name(no), None, "{no}");
        }
    }
}

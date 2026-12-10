//! Smart routing: which device is told, by which path. Pure.
//!
//! The rules (the defaults, see the PR for the open choices):
//!
//! 1. A count of zero sends nothing.
//! 2. Every desktop browser gets Web Push.
//! 3. If an iPhone (Companion app) is registered **and** `[notify] ha_service`
//!    is set, the phone is told by the HA path: one delivery, because the HA
//!    alert event and the one HA automation reach the one phone. Registering
//!    two iPhones does not send two (the service names one phone).
//! 4. An iPhone is registered but no service is set: it is skipped with
//!    [`SkipReason::NoHaService`], never silently, so the Portal can say why.
//! 5. An iPhone browser gets Web Push **only while the HA path is not
//!    routable** (rule 3 did not apply): the fallback, not a duplicate.
//!
//! Both kinds go to every device by default; there is no per-kind or
//! time-of-day filtering yet. The text is the same everywhere ([`crate::text`]).

use crate::config::{Config, valid_service};
use crate::kinds::{DeviceKind, Kind};
use crate::registry::Registry;
use crate::text;

/// How one delivery travels.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Path {
    /// Web Push to the registered browser with this device id.
    WebPush { device: String },
    /// The HA path: FlynnOS's alert event, then the HA automation calls this
    /// `notify.mobile_app_*` service. FlynnOS publishes the event itself
    /// (`flynnos-ha-export`); nothing here calls the service.
    HaApp { service: String },
}

/// One message to send. Only these fields ever leave (RL-62).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Delivery {
    pub path: Path,
    pub kind: Kind,
    pub count: u32,
    pub title: &'static str,
    pub body: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SkipReason {
    /// An iPhone is registered but `notify.ha_service` is not set.
    NoHaService,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Skip {
    pub device: String,
    pub reason: SkipReason,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Plan {
    pub deliveries: Vec<Delivery>,
    pub skipped: Vec<Skip>,
}

pub fn plan(kind: Kind, count: u32, registry: &Registry, config: &Config) -> Plan {
    let mut out = Plan::default();
    let Some(body) = text::body(kind, count) else {
        return out;
    };
    let make = |path: Path| Delivery {
        path,
        kind,
        count,
        title: text::TITLE,
        body: body.clone(),
    };

    for d in registry.of_kind(DeviceKind::DesktopBrowser) {
        out.deliveries.push(make(Path::WebPush {
            device: d.id.clone(),
        }));
    }

    let mut ha_routed = false;
    let phones: Vec<_> = registry.of_kind(DeviceKind::Iphone).collect();
    if !phones.is_empty() {
        // `Config` has public fields, so a service that never went through
        // `from_values` counts as not set rather than reaching a delivery
        match config.ha_service.as_deref().filter(|s| valid_service(s)) {
            Some(service) => {
                out.deliveries.push(make(Path::HaApp {
                    service: service.to_owned(),
                }));
                ha_routed = true;
            }
            None => {
                for d in phones {
                    out.skipped.push(Skip {
                        device: d.id.clone(),
                        reason: SkipReason::NoHaService,
                    });
                }
            }
        }
    }

    if !ha_routed {
        for d in registry.of_kind(DeviceKind::IphoneBrowser) {
            out.deliveries.push(make(Path::WebPush {
                device: d.id.clone(),
            }));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reg(devs: &[(&str, DeviceKind)]) -> Registry {
        let mut r = Registry::default();
        for (id, k) in devs {
            r.register(id, *k, 0).unwrap();
        }
        r
    }

    fn cfg(service: Option<&str>) -> Config {
        Config::from_values(service.map(String::from), None).unwrap()
    }

    const SVC: &str = "notify.mobile_app_example_phone";

    #[test]
    fn both_paths_when_a_browser_and_the_phone_are_registered() {
        let r = reg(&[
            ("desk-1", DeviceKind::DesktopBrowser),
            ("phone-1", DeviceKind::Iphone),
        ]);
        let p = plan(Kind::NeedsYou, 1, &r, &cfg(Some(SVC)));
        assert_eq!(p.deliveries.len(), 2);
        assert_eq!(
            p.deliveries[0].path,
            Path::WebPush {
                device: "desk-1".into()
            }
        );
        assert_eq!(
            p.deliveries[1].path,
            Path::HaApp {
                service: SVC.into()
            }
        );
        assert!(p.deliveries.iter().all(|d| d.body == "1 thing needs you"));
        assert!(p.skipped.is_empty());
    }

    #[test]
    fn a_service_that_skipped_validation_is_not_routed() {
        let r = reg(&[("phone-1", DeviceKind::Iphone)]);
        for bad in [
            "notify.persistent_notification",
            "notify.mobile_app_x\nservice: shell_command.x",
            "",
        ] {
            let c = Config {
                ha_service: Some(bad.into()),
                ..Config::default()
            };
            let p = plan(Kind::NeedsYou, 1, &r, &c);
            assert!(p.deliveries.is_empty(), "{bad:?}");
            assert_eq!(
                p.skipped,
                [Skip {
                    device: "phone-1".into(),
                    reason: SkipReason::NoHaService
                }]
            );
        }
    }

    #[test]
    fn zero_sends_nothing() {
        let r = reg(&[("phone-1", DeviceKind::Iphone)]);
        assert_eq!(plan(Kind::Down, 0, &r, &cfg(Some(SVC))), Plan::default());
    }

    #[test]
    fn two_phones_make_one_ha_delivery() {
        let r = reg(&[("a", DeviceKind::Iphone), ("b", DeviceKind::Iphone)]);
        let p = plan(Kind::Down, 2, &r, &cfg(Some(SVC)));
        assert_eq!(p.deliveries.len(), 1);
        assert_eq!(p.deliveries[0].body, "2 things are down");
    }

    #[test]
    fn a_phone_with_no_service_is_skipped_loudly_not_dropped() {
        let r = reg(&[("phone-1", DeviceKind::Iphone)]);
        let p = plan(Kind::NeedsYou, 2, &r, &cfg(None));
        assert!(p.deliveries.is_empty());
        assert_eq!(
            p.skipped,
            [Skip {
                device: "phone-1".into(),
                reason: SkipReason::NoHaService
            }]
        );
    }

    #[test]
    fn the_iphone_browser_is_only_the_fallback() {
        let r = reg(&[
            ("phone-1", DeviceKind::Iphone),
            ("pwa-1", DeviceKind::IphoneBrowser),
        ]);
        let with_ha = plan(Kind::NeedsYou, 1, &r, &cfg(Some(SVC)));
        assert_eq!(
            with_ha.deliveries.len(),
            1,
            "no duplicate on the same phone"
        );
        assert!(matches!(with_ha.deliveries[0].path, Path::HaApp { .. }));

        let without = plan(Kind::NeedsYou, 1, &r, &cfg(None));
        assert_eq!(without.deliveries.len(), 1, "the fallback takes over");
        assert_eq!(
            without.deliveries[0].path,
            Path::WebPush {
                device: "pwa-1".into()
            }
        );
        assert_eq!(without.skipped.len(), 1);
    }

    #[test]
    fn the_iphone_browser_alone_gets_web_push() {
        let r = reg(&[("pwa-1", DeviceKind::IphoneBrowser)]);
        let p = plan(Kind::Down, 1, &r, &cfg(Some(SVC)));
        assert_eq!(p.deliveries.len(), 1);
    }

    #[test]
    fn text_never_carries_a_name() {
        let r = reg(&[("desk-1", DeviceKind::DesktopBrowser)]);
        for kind in Kind::ALL {
            for n in [1, 2, 99] {
                let p = plan(kind, n, &r, &cfg(None));
                let body = &p.deliveries[0].body;
                assert!(
                    body.chars()
                        .all(|c| c.is_ascii_digit() || c.is_ascii_lowercase() || c == ' '),
                    "{body}"
                );
            }
        }
    }

    #[test]
    fn an_empty_registry_sends_nothing() {
        let p = plan(Kind::NeedsYou, 5, &Registry::default(), &cfg(Some(SVC)));
        assert_eq!(p, Plan::default());
    }
}

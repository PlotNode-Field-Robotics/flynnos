//! The two message kinds and the three device kinds.

use serde::{Deserialize, Serialize};

/// What happened. Two kinds only (Fable v2); a third is a design decision.
/// The ids are the HA alert event's types, so the two sides agree.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    /// Tickets are waiting on Flynn.
    NeedsYou,
    /// Something on the Up list is down, failed or stale.
    Down,
}

impl Kind {
    pub const ALL: [Kind; 2] = [Kind::NeedsYou, Kind::Down];

    /// The event type used on the HA alert entity.
    pub fn id(self) -> &'static str {
        match self {
            Kind::NeedsYou => "needs_you",
            Kind::Down => "something_down",
        }
    }

    pub fn from_id(s: &str) -> Option<Kind> {
        Kind::ALL.into_iter().find(|k| k.id() == s)
    }
}

/// What a signed-in device is, which decides how it is told.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeviceKind {
    /// A desktop browser: Web Push.
    DesktopBrowser,
    /// The iPhone with the HA Companion app: the HA alert event and an HA
    /// `notify.mobile_app_*` automation.
    Iphone,
    /// The iPhone's browser (Web Push): the fallback while the HA path is
    /// not set up or not wanted.
    IphoneBrowser,
}

impl DeviceKind {
    pub const ALL: [DeviceKind; 3] = [
        DeviceKind::DesktopBrowser,
        DeviceKind::Iphone,
        DeviceKind::IphoneBrowser,
    ];

    pub fn id(self) -> &'static str {
        match self {
            DeviceKind::DesktopBrowser => "desktop_browser",
            DeviceKind::Iphone => "iphone",
            DeviceKind::IphoneBrowser => "iphone_browser",
        }
    }

    pub fn from_id(s: &str) -> Option<DeviceKind> {
        DeviceKind::ALL.into_iter().find(|k| k.id() == s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_round_trip_and_match_the_ha_event_types() {
        for k in Kind::ALL {
            assert_eq!(Kind::from_id(k.id()), Some(k));
        }
        assert_eq!(Kind::NeedsYou.id(), "needs_you");
        assert_eq!(Kind::Down.id(), "something_down");
        for k in DeviceKind::ALL {
            assert_eq!(DeviceKind::from_id(k.id()), Some(k));
        }
        assert_eq!(Kind::from_id("other"), None);
        assert_eq!(DeviceKind::from_id(""), None);
    }
}

//! What should be running (FT-1374): the state report a Tentacle sends with
//! its heartbeat, and the names both sides agree on.
//!
//! The list of expected units, containers and mounts lives in the device's
//! dependency map on the server ([`crate::incident::DependencyMap`]). The
//! Tentacle does not know it: it says what **is** active, and Kora judges.
//!
//! Three answers are kept apart for each section, and "unknown" is never
//! turned into "empty":
//!
//! * the section is missing: this device has no such thing (not available
//!   here);
//! * the section has no `items`: it could not be read (unknown);
//! * the section has `items`, maybe none: that is what there was.
//!
//! A name the Tentacle would not send ([`unit_sent`], [`container_sent`],
//! [`mount_sent`]) cannot be judged: Kora checks the expected names with the
//! same functions, so an item that is left out is never called missing.
//!
//! Pure logic: no I/O.

use serde::{Deserialize, Serialize};

use crate::Scrubber;
use crate::reality::{UnitReport, unit_name_ok};

/// The event field Kora sets on the events she makes herself about an
/// expected item. She takes it off every event a device sends.
pub const FIELD_EXPECTED: &str = "expected";
/// The playbook for an expected item that is not running.
pub const PLAYBOOK: &str = "expected_missing";

/// Most active units (and their other names) in one report.
pub const MAX_ACTIVE_UNITS: usize = 512;
/// Most one-shot services named in one report.
pub const MAX_ONESHOTS: usize = 512;
/// Most mount targets in one report.
pub const MAX_MOUNTS: usize = 128;
/// Longest mount target.
pub const MAX_MOUNT_LEN: usize = 256;
/// Most containers in one report.
pub const MAX_CONTAINERS: usize = 128;
/// Longest container name.
pub const MAX_CONTAINER_NAME: usize = 128;
/// How often a Tentacle sends the report.
pub const REPORT_EVERY_MS: i64 = 2 * 60 * 1000;

/// Mounts under these are not reported: the system's own, and the ones a
/// container engine makes by the dozen.
const MOUNTS_LEFT_OUT: &[&str] = &[
    "/proc",
    "/sys",
    "/dev",
    "/run/docker",
    "/run/containerd",
    "/run/user",
    "/var/lib/docker",
    "/var/lib/containers",
    "/var/lib/kubelet",
    "/snap",
    "/var/snap",
];

fn unchanged(scrubber: &mut Scrubber, s: &str) -> bool {
    scrubber.scrub(s).text == s
}

/// Is this a unit name a report carries?
pub fn unit_sent(scrubber: &mut Scrubber, name: &str) -> bool {
    unit_name_ok(name) && unchanged(scrubber, name)
}

/// Is this a container name a report carries?
pub fn container_sent(scrubber: &mut Scrubber, name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_CONTAINER_NAME
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        && unchanged(scrubber, name)
}

/// Is this a mount target a report carries?
pub fn mount_sent(scrubber: &mut Scrubber, path: &str) -> bool {
    path.starts_with('/')
        && path.len() <= MAX_MOUNT_LEN
        && !path.chars().any(char::is_control)
        && !MOUNTS_LEFT_OUT.iter().any(|p| {
            path.strip_prefix(p)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
        })
        && unchanged(scrubber, path)
}

/// One part of a report that this device has.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Section<T> {
    /// What there was; `None`: it could not be read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub items: Option<Vec<T>>,
    /// Why there are none: there were more than a report carries.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub over: bool,
}

impl<T> Default for Section<T> {
    fn default() -> Self {
        Section {
            items: None,
            over: false,
        }
    }
}

impl<T> Section<T> {
    /// A section read whole.
    pub fn of(items: Vec<T>) -> Section<T> {
        Section {
            items: Some(items),
            over: false,
        }
    }

    /// A section with more in it than `max`.
    pub fn over() -> Section<T> {
        Section {
            items: None,
            over: true,
        }
    }

    /// Had it more than `max`?
    pub fn too_many(&self, max: usize) -> bool {
        self.over || self.items.as_ref().is_some_and(|i| i.len() > max)
    }

    /// The items, if the section was read and is within `max`. One over the
    /// limit is not believed: what it left out is not known.
    pub fn read(&self, max: usize) -> Option<&[T]> {
        self.items.as_deref().filter(|i| i.len() <= max)
    }
}

/// One container: its name, state and health, and nothing else of it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContainerState {
    pub name: String,
    /// `running`, `exited`, `restarting`...
    pub state: String,
    /// `healthy`, `unhealthy`, `starting`; empty with no health check.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub health: String,
}

/// What is active on a device.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StateReport {
    /// Active services, sockets and timers of the system manager.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub units: Option<Section<String>>,
    /// Services of `Type=oneshot`: they are meant to end.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub oneshot: Vec<String>,
    /// Mount targets.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mounts: Option<Section<String>>,
    /// Containers, running or not.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub containers: Option<Section<ContainerState>>,
    /// The installed unit files, sent like the loaded list: in full when
    /// changed, else its digest alone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub installed: Option<UnitReport>,
    /// There are more unit files than a list carries: none is sent.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub installed_over: bool,
}

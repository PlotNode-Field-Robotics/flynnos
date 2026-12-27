//! The HA **Install** button (FT-310, F-065.4, F-067.1).
//!
//! An MQTT *update* entity on the FlynnOS device shows the installed build
//! against the latest one. Pressing Install in HA publishes one fixed
//! payload on one command topic. That is the **only inbound MQTT command**
//! FlynnOS has (RL-62: no device control through HA), so it is parsed by
//! exactly one function ([`parse_command`]) and everything else is dropped:
//!
//! * the topic must be exactly `<topic_prefix>/update/install`;
//! * the payload must be exactly `INSTALL` (no spaces, no JSON, no version);
//! * a **retained** message is ignored (a retained press would fire again at
//!   every reconnect) and so is a redelivery (`dup`).
//!
//! Even then nothing is installed by this crate. The [`Gate`] only starts the
//! one configured systemd unit (`[ha_export] install_unit`), which runs the
//! updater script; that script installs only the latest signed build,
//! verifies the checksum and the build attestation itself, and puts the old
//! binaries back if the new ones do not come up. A press when no newer
//! build is known, or within [`COOLDOWN_S`] of the last one, does nothing.
//! Flynn's own press needs no approval (F-065.1).
//!
//! "Installed" is the short sha in the update script's stamp; "latest" is
//! the same stamp format in `[ha_export] latest_file`, which the script
//! writes. No file: latest is unknown and the entity says so (it never claims
//! "up to date" on a guess). A newer build that failed is not the latest: the
//! script writes the installed build there with the failed one as a third
//! word, and the entity's release summary names it.

use crate::collect::parse_stamp;
use crate::config::HaExport;
use crate::entities::{DEVICE_ID, DEVICE_NAME, availability};
use serde_json::{Map, Value, json};
use std::path::Path;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

/// The one payload Install sends.
pub const COMMAND_PAYLOAD: &str = "INSTALL";
/// The entity's id fragment: fixed for good.
pub const OBJECT: &str = "flynnos_update";
/// A second press within this many seconds of an install start is ignored.
pub const COOLDOWN_S: i64 = 600;

/// The one command topic: the only topic FlynnOS ever subscribes to.
pub fn command_topic(cfg: &HaExport) -> String {
    format!("{}/update/install", cfg.topic_prefix)
}

pub fn state_topic(cfg: &HaExport) -> String {
    format!("{}/update", cfg.topic_prefix)
}

pub fn discovery_topic(cfg: &HaExport) -> String {
    format!(
        "{}/update/{DEVICE_ID}/{OBJECT}/config",
        cfg.discovery_prefix
    )
}

/// The topics FlynnOS subscribes to: the one command topic when the Install
/// button is on (`install_unit` set), nothing otherwise.
pub fn subscriptions(cfg: &HaExport) -> Vec<String> {
    if cfg.install_unit.is_some() {
        vec![command_topic(cfg)]
    } else {
        Vec::new()
    }
}

pub fn discovery_payload(cfg: &HaExport, version: &str) -> Value {
    let mut device = json!({
        "identifiers": [DEVICE_ID],
        "name": DEVICE_NAME,
        "manufacturer": "FlynnOS",
        "model": "flynnosd on Raspberry Pi CM4",
        "sw_version": version,
    });
    if let Some(url) = &cfg.portal_url {
        device["configuration_url"] = json!(url);
    }
    json!({
        "name": "FlynnOS update",
        "unique_id": format!("{DEVICE_ID}_{OBJECT}"),
        "has_entity_name": true,
        "state_topic": state_topic(cfg),
        "command_topic": command_topic(cfg),
        "payload_install": COMMAND_PAYLOAD,
        "qos": 1,
        "retain": false,
        "device_class": "firmware",
        "icon": "mdi:update",
        "availability_topic": availability(cfg),
        "payload_available": "online",
        "payload_not_available": "offline",
        "device": device,
        "origin": {"name": "flynnos-ha-export", "sw_version": version},
    })
}

/// A build as the update script stamps it: a short sha and a build time.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Build {
    pub sha: Option<String>,
    pub epoch: Option<i64>,
}

impl Build {
    /// From stamp text, `<sha> <epoch>`.
    pub fn parse(text: &str) -> Build {
        let (epoch, sha) = parse_stamp(text);
        Build { sha, epoch }
    }

    /// Read a stamp file; an unreadable one is an unknown build.
    pub fn read(path: &Path) -> Build {
        std::fs::read_to_string(path).map_or_else(|_| Build::default(), |t| Build::parse(&t))
    }
}

/// The newer build the latest file says has failed: its third word.
pub fn rejected_in(text: &str) -> Option<String> {
    parse_stamp(text.split_whitespace().nth(2)?).1
}

/// Installed against latest.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UpdateInfo {
    pub installed: Build,
    pub latest: Build,
    /// A newer build that failed here and is not offered.
    pub rejected: Option<String>,
}

impl UpdateInfo {
    /// A newer build is known: both shas known and different, and, when both
    /// build times are known, the latest is the later (the updater refuses a
    /// downgrade, so it is not offered).
    pub fn available(&self) -> bool {
        match (&self.installed.sha, &self.latest.sha) {
            (Some(i), Some(l)) if !i.eq_ignore_ascii_case(l) => {
                match (self.installed.epoch, self.latest.epoch) {
                    (Some(ie), Some(le)) => le > ie,
                    _ => true,
                }
            }
            _ => false,
        }
    }

    /// The state JSON HA's update entity reads. A version that is not known
    /// is left out, never guessed.
    pub fn json(&self) -> Value {
        let mut m = Map::new();
        m.insert("title".into(), json!("FlynnOS"));
        // always sent, empty too: Home Assistant keeps a key that is left out
        let summary = self.rejected.as_ref().map_or_else(String::new, |s| {
            format!("Build {s} failed on ARCADE and is not offered.")
        });
        m.insert("release_summary".into(), json!(summary));
        if let Some(s) = &self.installed.sha {
            m.insert("installed_version".into(), json!(s));
        }
        if let Some(s) = &self.latest.sha {
            m.insert("latest_version".into(), json!(s));
        }
        Value::Object(m)
    }
}

/// The one thing a message can ask for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    Install,
}

/// The only parser of inbound MQTT. `Some` only for a fresh, non-retained
/// message on exactly the command topic whose payload is exactly
/// [`COMMAND_PAYLOAD`]; `None` for everything else, with no error and no
/// echo of what arrived.
pub fn parse_command(
    command_topic: &str,
    topic: &str,
    payload: &[u8],
    retain: bool,
    dup: bool,
) -> Option<Command> {
    (!retain && !dup && topic == command_topic && payload == COMMAND_PAYLOAD.as_bytes())
        .then_some(Command::Install)
}

/// Starts the install: the daemon's implementation starts one systemd unit.
pub trait Installer: Send + Sync {
    fn start(&self) -> Result<(), String>;
}

/// What a message came to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Not the command: dropped without a trace.
    Ignored,
    /// The command, but no newer build is known.
    NoUpdate,
    /// The command, but an install was started a moment ago.
    Cooling,
    /// The install was started.
    Started,
    /// The command, but starting the install failed (a short reason).
    Failed(String),
}

/// Between the broker and the installer: parse, check, rate-limit, start.
pub struct Gate {
    topic: String,
    installer: Arc<dyn Installer>,
    available: Arc<AtomicBool>,
    last_start: Mutex<Option<i64>>,
}

impl Gate {
    pub fn new(cfg: &HaExport, installer: Arc<dyn Installer>, available: Arc<AtomicBool>) -> Gate {
        Gate {
            topic: command_topic(cfg),
            installer,
            available,
            last_start: Mutex::new(None),
        }
    }

    /// One inbound message. `now` is epoch seconds.
    pub fn handle(
        &self,
        topic: &str,
        payload: &[u8],
        retain: bool,
        dup: bool,
        now: i64,
    ) -> Outcome {
        if parse_command(&self.topic, topic, payload, retain, dup).is_none() {
            return Outcome::Ignored;
        }
        if !self.available.load(Ordering::SeqCst) {
            return Outcome::NoUpdate;
        }
        let mut last = self.last_start.lock().unwrap_or_else(|e| e.into_inner());
        if last.is_some_and(|t| (now - t).abs() < COOLDOWN_S) {
            return Outcome::Cooling;
        }
        match self.installer.start() {
            Ok(()) => {
                *last = Some(now);
                Outcome::Started
            }
            Err(e) => Outcome::Failed(e),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicU32;

    fn cfg() -> HaExport {
        HaExport {
            enabled: true,
            host: "mqtt.example".into(),
            install_unit: Some("flynnos-update.service".into()),
            ..HaExport::default()
        }
    }

    struct Fake(AtomicU32, Option<String>);
    impl Installer for Fake {
        fn start(&self) -> Result<(), String> {
            self.0.fetch_add(1, Ordering::SeqCst);
            self.1.clone().map_or(Ok(()), Err)
        }
    }

    fn gate(avail: bool, fail: Option<&str>) -> (Gate, Arc<Fake>) {
        let f = Arc::new(Fake(AtomicU32::new(0), fail.map(String::from)));
        let g = Gate::new(&cfg(), f.clone(), Arc::new(AtomicBool::new(avail)));
        (g, f)
    }

    const T: &str = "flynnos/arcade/update/install";

    #[test]
    fn the_one_command_starts_one_install() {
        let (g, f) = gate(true, None);
        assert_eq!(
            g.handle(T, b"INSTALL", false, false, 1000),
            Outcome::Started
        );
        assert_eq!(f.0.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn every_other_topic_or_payload_is_ignored() {
        let (g, f) = gate(true, None);
        let bad_payloads: [&[u8]; 14] = [
            b"",
            b"install",
            b"INSTALL ",
            b" INSTALL",
            b"INSTALL\n",
            b"INSTALL\0",
            b"INSTALL INSTALL",
            b"{\"install\":true}",
            b"ON",
            b"1",
            b"RESTART",
            b"INSTALL;reboot",
            b"\xff\xfe",
            b"INSTALL=abc1234",
        ];
        for p in bad_payloads {
            assert_eq!(
                g.handle(T, p, false, false, 1000),
                Outcome::Ignored,
                "{p:?}"
            );
        }
        let bad_topics = [
            "",
            "flynnos/arcade/update/install/",
            "flynnos/arcade/update/install/extra",
            "flynnos/arcade/update",
            "flynnos/arcade/state",
            "flynnos/arcade/availability",
            "flynnos/arcade/Update/install",
            "flynnos/arcade/update/#",
            "flynnos/arcade/+/install",
            "flynnos/other/update/install",
            "homeassistant/status",
            "homeassistant/update/arcade_flynnos/flynnos_update/set",
            "flynnos/arcade/restart",
            "flynnos/arcade/set",
            "$SYS/broker/uptime",
        ];
        for t in bad_topics {
            assert_eq!(
                g.handle(t, b"INSTALL", false, false, 1000),
                Outcome::Ignored,
                "{t}"
            );
        }
        // the right topic and payload, but retained or redelivered
        assert_eq!(g.handle(T, b"INSTALL", true, false, 1000), Outcome::Ignored);
        assert_eq!(g.handle(T, b"INSTALL", false, true, 1000), Outcome::Ignored);
        assert_eq!(f.0.load(Ordering::SeqCst), 0, "nothing was started");
    }

    #[test]
    fn parse_command_is_exact() {
        assert_eq!(
            parse_command(T, T, b"INSTALL", false, false),
            Some(Command::Install)
        );
        assert_eq!(parse_command(T, T, b"INSTALL", true, false), None);
        assert_eq!(parse_command(T, "x", b"INSTALL", false, false), None);
        assert_eq!(parse_command(T, T, b"Install", false, false), None);
    }

    #[test]
    fn no_press_without_a_newer_build_and_no_double_press() {
        let (g, f) = gate(false, None);
        assert_eq!(
            g.handle(T, b"INSTALL", false, false, 1000),
            Outcome::NoUpdate
        );
        assert_eq!(f.0.load(Ordering::SeqCst), 0);
        let (g, f) = gate(true, None);
        assert_eq!(
            g.handle(T, b"INSTALL", false, false, 1000),
            Outcome::Started
        );
        assert_eq!(
            g.handle(T, b"INSTALL", false, false, 1100),
            Outcome::Cooling
        );
        assert_eq!(f.0.load(Ordering::SeqCst), 1);
        assert_eq!(
            g.handle(T, b"INSTALL", false, false, 1000 + COOLDOWN_S),
            Outcome::Started
        );
        assert_eq!(f.0.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn a_failed_start_is_reported_and_can_be_tried_again() {
        let (g, f) = gate(true, Some("no such unit"));
        assert_eq!(
            g.handle(T, b"INSTALL", false, false, 1000),
            Outcome::Failed("no such unit".into())
        );
        assert_eq!(
            g.handle(T, b"INSTALL", false, false, 1001),
            Outcome::Failed("no such unit".into()),
            "a failure does not start the cooldown"
        );
        assert_eq!(f.0.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn the_only_subscription_is_the_one_command_topic_and_only_when_on() {
        let on = subscriptions(&cfg());
        assert_eq!(on, [T]);
        assert!(!on[0].contains(['+', '#']), "no wildcard");
        let off = HaExport {
            install_unit: None,
            ..cfg()
        };
        assert!(subscriptions(&off).is_empty(), "off: subscribes to nothing");
    }

    #[test]
    fn the_entity_offers_install_with_the_one_payload() {
        let p = discovery_payload(&cfg(), "0.1.0");
        assert_eq!(
            discovery_topic(&cfg()),
            "homeassistant/update/arcade_flynnos/flynnos_update/config"
        );
        assert_eq!(p["command_topic"], T);
        assert_eq!(p["payload_install"], "INSTALL");
        assert_eq!(p["retain"], false, "a press is never retained");
        assert_eq!(p["state_topic"], "flynnos/arcade/update");
        assert_eq!(p["device"]["identifiers"], json!(["arcade_flynnos"]));
        assert_eq!(p["unique_id"], "arcade_flynnos_flynnos_update");
    }

    fn build(sha: &str, epoch: i64) -> Build {
        Build {
            sha: Some(sha.into()),
            epoch: Some(epoch),
        }
    }

    #[test]
    fn available_needs_two_known_different_builds_and_never_a_downgrade() {
        let info = |i: Build, l: Build| UpdateInfo {
            installed: i,
            latest: l,
            rejected: None,
        };
        assert!(info(build("aaaaaaa", 10), build("bbbbbbb", 20)).available());
        assert!(!info(build("aaaaaaa", 10), build("aaaaaaa", 10)).available());
        assert!(
            !info(build("aaaaaaa", 20), build("bbbbbbb", 10)).available(),
            "older is not offered"
        );
        assert!(!info(Build::default(), build("bbbbbbb", 20)).available());
        assert!(!info(build("aaaaaaa", 10), Build::default()).available());
        let no_times = Build {
            sha: Some("bbbbbbb".into()),
            epoch: None,
        };
        assert!(info(build("aaaaaaa", 10), no_times).available());
    }

    #[test]
    fn the_state_never_guesses_a_version() {
        let j = UpdateInfo {
            installed: build("abc1234", 10),
            latest: Build::default(),
            rejected: None,
        }
        .json();
        assert_eq!(j["installed_version"], "abc1234");
        assert!(j.get("latest_version").is_none(), "unknown is left out");
        let j = UpdateInfo::default().json();
        assert!(j.get("installed_version").is_none());
        let j = UpdateInfo {
            installed: build("abc1234", 10),
            latest: build("def5678", 20),
            rejected: None,
        }
        .json();
        assert_eq!(j["latest_version"], "def5678");
    }

    #[test]
    fn a_failed_build_is_named_and_not_offered() {
        let text = "abc1234 10 def5678 \n";
        let info = UpdateInfo {
            installed: build("abc1234", 10),
            latest: Build::parse(text),
            rejected: rejected_in(text),
        };
        assert!(!info.available());
        assert_eq!(info.json()["latest_version"], "abc1234");
        assert_eq!(
            info.json()["release_summary"],
            "Build def5678 failed on ARCADE and is not offered."
        );
        assert_eq!(rejected_in("abc1234 10\n"), None);
        assert_eq!(UpdateInfo::default().json()["release_summary"], "");
    }

    #[test]
    fn builds_read_from_the_stamp_format() {
        let b = Build::parse("abc1234def 1700000000\n");
        assert_eq!(b.sha.as_deref(), Some("abc1234"));
        assert_eq!(b.epoch, Some(1_700_000_000));
        assert_eq!(Build::parse("garbage"), Build::default());
        assert_eq!(
            Build::read(Path::new("/nonexistent/stamp")),
            Build::default()
        );
    }
}
